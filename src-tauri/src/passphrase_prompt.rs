//! A passphrase dialog the native side asks for, in its own window.
//!
//! The shell webview (`main`) is hidden whenever a node or an offline package
//! is on screen, so a prompt raised *there* surfaces only after the user goes
//! home — which is how a "save to device" click ended up asking for a password
//! at the wrong moment. The dialog is therefore a separate window that opens on
//! top of whatever is visible, and the answer goes straight back to the Rust task
//! that asked: the phrase never passes through the shell's JavaScript.
//!
//! On mobile there is no second window, so the request is handed to the shell
//! (which is brought to the front) and answered through the same commands.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::error::{AppError, AppResult};

pub const PROMPT_WINDOW_LABEL: &str = "passphrase";
const SHELL_LABEL: &str = "main";

/// What the dialog shows. Everything here is chosen by native code, never by a
/// remote page, so the text can be trusted as ours.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PromptSpec {
    pub title: String,
    pub subtitle: String,
    pub submit_label: String,
    /// Ask twice and require both to match (for a passphrase being created).
    pub confirm: bool,
    /// Shown above the field, for a previous wrong answer.
    pub error: Option<String>,
    /// Smallest accepted length when creating; `None` accepts anything non-empty.
    pub min_len: Option<usize>,
}

impl PromptSpec {
    pub fn unlock(title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            submit_label: "Подтвердить".into(),
            confirm: false,
            error: None,
            min_len: None,
        }
    }

    pub fn create(title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            confirm: true,
            submit_label: "Запечатать".into(),
            min_len: Some(8),
            ..Self::unlock(title, subtitle)
        }
    }

    pub fn with_error(mut self, error: Option<&str>) -> Self {
        self.error = error.map(str::to_owned);
        self
    }
}

type Answer = Option<Zeroizing<String>>;

struct Pending {
    spec: PromptSpec,
    reply: oneshot::Sender<Answer>,
}

/// Holds the one open request. Requests are serialized: a second `ask` waits for
/// the first dialog to be answered instead of stacking windows.
#[derive(Default)]
pub struct PassphrasePrompter {
    gate: tokio::sync::Mutex<()>,
    pending: Mutex<Option<Pending>>,
}

impl PassphrasePrompter {
    /// Register a request and return where its answer will arrive.
    fn begin(&self, spec: PromptSpec) -> oneshot::Receiver<Answer> {
        let (reply, answer) = oneshot::channel();
        let mut slot = self.pending.lock().expect("prompt slot poisoned");
        // A request that was never answered (its window vanished) must not
        // strand its caller: dropping the sender resolves it as cancelled.
        *slot = Some(Pending { spec, reply });
        answer
    }

    fn spec(&self) -> Option<PromptSpec> {
        self.pending
            .lock()
            .expect("prompt slot poisoned")
            .as_ref()
            .map(|pending| pending.spec.clone())
    }

    fn resolve(&self, answer: Answer) {
        let pending = self.pending.lock().expect("prompt slot poisoned").take();
        if let Some(pending) = pending {
            let _ = pending.reply.send(answer);
        }
    }

    fn submit(&self, value: String) {
        // An empty answer is a cancel: no flow accepts a blank passphrase.
        let value = Zeroizing::new(value);
        if value.is_empty() {
            self.resolve(None);
        } else {
            self.resolve(Some(value));
        }
    }

    /// Ask the user. `None` means they cancelled or closed the window.
    pub async fn ask(&self, app: &AppHandle, spec: PromptSpec) -> Answer {
        let _turn = self.gate.lock().await;
        let confirm = spec.confirm;
        let answer = self.begin(spec);
        if let Err(error) = open_dialog(app, confirm) {
            eprintln!("[passphrase] could not open the dialog: {error}");
            self.resolve(None);
        }
        let result = answer.await.unwrap_or(None);
        close_dialog(app);
        result
    }
}

#[cfg(not(mobile))]
fn open_dialog(app: &AppHandle, confirm: bool) -> AppResult<()> {
    use tauri::{Emitter, WebviewUrl, WebviewWindowBuilder, WindowEvent};

    if let Some(existing) = app.get_webview_window(PROMPT_WINDOW_LABEL) {
        // A leftover from a previous request: reuse it, it reads its spec afresh.
        let _ = existing.emit("passphrase-prompt-changed", ());
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let mut builder = WebviewWindowBuilder::new(
        app,
        PROMPT_WINDOW_LABEL,
        WebviewUrl::App("index.html?view=passphrase".into()),
    )
    .title(crate::i18n::tr(
        "Netsanctum — парольная фраза",
        "Netsanctum — passphrase",
    ))
    // Two fields and a hint need more room than one.
    .inner_size(460.0, if confirm { 480.0 } else { 392.0 })
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .center()
    .focused(true);
    if let Some(shell) = app.get_webview_window(SHELL_LABEL) {
        builder = builder
            .parent(&shell)
            .map_err(|error| AppError::Internal(error.to_string()))?;
    }
    let window = builder
        .build()
        .map_err(|error| AppError::Internal(error.to_string()))?;
    // Closing the window by any route (the OS, Alt+F4, our own Cancel) counts as
    // cancelling whatever is still waiting.
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed) {
            handle.state::<PassphrasePrompter>().resolve(None);
        }
    });
    Ok(())
}

#[cfg(mobile)]
fn open_dialog(app: &AppHandle, _confirm: bool) -> AppResult<()> {
    use tauri::Emitter;
    // No second window on mobile: the shell shows the same dialog as an overlay.
    app.emit_to(SHELL_LABEL, "passphrase-prompt-requested", ())
        .map_err(|error| AppError::Internal(error.to_string()))
}

fn close_dialog(app: &AppHandle) {
    #[cfg(not(mobile))]
    if let Some(window) = app.get_webview_window(PROMPT_WINDOW_LABEL) {
        let _ = window.destroy();
    }
    #[cfg(mobile)]
    {
        use tauri::Emitter;
        let _ = app.emit_to(SHELL_LABEL, "passphrase-prompt-closed", ());
    }
}

/// Only the dialog window (or, on mobile, the shell that hosts it) may answer.
/// A page loaded from a node has no business reading or settling a prompt.
fn from_dialog(window: &WebviewWindow) -> AppResult<()> {
    match window.label() {
        PROMPT_WINDOW_LABEL | SHELL_LABEL => Ok(()),
        _ => Err(AppError::Internal(
            "passphrase prompt: caller not allowed".into(),
        )),
    }
}

#[tauri::command]
pub fn passphrase_prompt_spec(
    window: WebviewWindow,
    prompter: State<'_, PassphrasePrompter>,
) -> AppResult<Option<PromptSpec>> {
    from_dialog(&window)?;
    Ok(prompter.spec())
}

#[tauri::command]
pub fn passphrase_prompt_submit(
    window: WebviewWindow,
    prompter: State<'_, PassphrasePrompter>,
    value: String,
) -> AppResult<()> {
    from_dialog(&window)?;
    prompter.submit(value);
    Ok(())
}

#[tauri::command]
pub fn passphrase_prompt_cancel(
    window: WebviewWindow,
    prompter: State<'_, PassphrasePrompter>,
) -> AppResult<()> {
    from_dialog(&window)?;
    prompter.resolve(None);
    Ok(())
}

/// Run `attempt` until it succeeds, asking for the passphrase whenever it needs
/// one: the first time none is known, and again — with the reason — after a
/// wrong one. `Ok(None)` means the user cancelled.
///
/// Kept free of any window so the retry rules can be tested on their own.
pub async fn with_passphrase<T, A, AF, Q, QF>(
    initial: Option<Zeroizing<String>>,
    max_wrong: usize,
    mut ask: Q,
    mut attempt: A,
) -> AppResult<Option<T>>
where
    A: FnMut(Option<Zeroizing<String>>) -> AF,
    AF: std::future::Future<Output = AppResult<T>>,
    Q: FnMut(Option<&'static str>) -> QF,
    QF: std::future::Future<Output = Answer>,
{
    let mut passphrase = initial;
    let mut wrong = 0_usize;
    let mut reason: Option<&'static str> = None;
    loop {
        match attempt(passphrase.clone()).await {
            Ok(value) => return Ok(Some(value)),
            Err(AppError::PassphraseRequired) => {}
            Err(AppError::WrongPassphrase) => {
                wrong += 1;
                if wrong > max_wrong {
                    return Err(AppError::WrongPassphrase);
                }
                reason = Some("Неверная парольная фраза. Попробуйте ещё раз.");
            }
            Err(other) => return Err(other),
        }
        match ask(reason).await {
            Some(next) => passphrase = Some(next),
            None => return Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn phrase(value: &str) -> Answer {
        Some(Zeroizing::new(value.to_owned()))
    }

    #[tokio::test]
    async fn submit_reaches_the_asker_and_clears_the_slot() {
        let prompter = PassphrasePrompter::default();
        let answer = prompter.begin(PromptSpec::unlock("t", "s"));
        assert_eq!(prompter.spec().unwrap().title, "t");
        prompter.submit("secret".into());
        assert_eq!(answer.await.unwrap().unwrap().as_str(), "secret");
        assert!(prompter.spec().is_none());
    }

    #[tokio::test]
    async fn cancel_and_blank_answers_are_both_cancellations() {
        let prompter = PassphrasePrompter::default();
        let answer = prompter.begin(PromptSpec::unlock("t", "s"));
        prompter.resolve(None);
        assert!(answer.await.unwrap().is_none());

        let answer = prompter.begin(PromptSpec::unlock("t", "s"));
        prompter.submit(String::new());
        assert!(answer.await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_dropped_request_resolves_as_cancelled_not_forever() {
        let prompter = PassphrasePrompter::default();
        let first = prompter.begin(PromptSpec::unlock("one", "s"));
        // A new request replaces a stranded one; the old caller must wake up.
        let _second = prompter.begin(PromptSpec::unlock("two", "s"));
        assert!(first.await.is_err(), "the stranded caller must be released");
        assert_eq!(prompter.spec().unwrap().title, "two");
    }

    #[test]
    fn creating_a_passphrase_asks_twice_with_a_minimum() {
        let spec = PromptSpec::create("Новый", "…");
        assert!(spec.confirm);
        assert_eq!(spec.min_len, Some(8));
        assert!(!PromptSpec::unlock("a", "b").confirm);
        assert_eq!(
            PromptSpec::unlock("a", "b")
                .with_error(Some("нет"))
                .error
                .as_deref(),
            Some("нет")
        );
    }

    #[tokio::test]
    async fn asks_once_then_succeeds() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let result = with_passphrase(
            None,
            3,
            move |reason| {
                counter.fetch_add(1, Ordering::SeqCst);
                assert!(reason.is_none());
                async { phrase("right") }
            },
            |passphrase| async move {
                match passphrase {
                    None => Err(AppError::PassphraseRequired),
                    Some(value) => Ok(value.as_str().to_owned()),
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(result.as_deref(), Some("right"));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_wrong_answer_asks_again_and_says_why() {
        let reasons = Arc::new(Mutex::new(Vec::new()));
        let seen = reasons.clone();
        let answers = Arc::new(Mutex::new(vec!["right", "wrong"]));
        let result = with_passphrase(
            None,
            3,
            move |reason| {
                seen.lock().unwrap().push(reason);
                let next = answers.lock().unwrap().pop().unwrap();
                async move { phrase(next) }
            },
            |passphrase| async move {
                match passphrase.as_deref().map(String::as_str) {
                    None => Err(AppError::PassphraseRequired),
                    Some("wrong") => Err(AppError::WrongPassphrase),
                    Some(other) => Ok(other.to_owned()),
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(result.as_deref(), Some("right"));
        let reasons = reasons.lock().unwrap();
        assert_eq!(reasons.len(), 2);
        assert!(reasons[0].is_none());
        assert!(reasons[1].unwrap().contains("Неверная"));
    }

    #[tokio::test]
    async fn cancelling_stops_without_an_error() {
        let result: AppResult<Option<()>> = with_passphrase(
            None,
            3,
            |_| async { None },
            |_| async { Err(AppError::PassphraseRequired) },
        )
        .await;
        assert!(result.unwrap().is_none());
    }

    #[tokio::test]
    async fn gives_up_after_too_many_wrong_answers() {
        let result: AppResult<Option<()>> = with_passphrase(
            None,
            2,
            |_| async { phrase("nope") },
            |_| async { Err(AppError::WrongPassphrase) },
        )
        .await;
        assert!(matches!(result, Err(AppError::WrongPassphrase)));
    }

    #[tokio::test]
    async fn other_errors_are_not_retried_or_prompted() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let result: AppResult<Option<()>> = with_passphrase(
            None,
            3,
            move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
                async { phrase("x") }
            },
            |_| async { Err(AppError::Download("boom".into())) },
        )
        .await;
        assert!(matches!(result, Err(AppError::Download(_))));
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }
}
