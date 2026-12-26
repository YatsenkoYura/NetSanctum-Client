//! The standard of permissions: one list for the whole client. The settings show
//! it, a module's manifest names its entries with a reason for each, and `needed`
//! says which of them a request of a page takes. There is no permission outside
//! this list and no way to the client's data past `needed`.
//!
//! To add one: a line in `STANDARD`, and the requests it covers in `needed`.
//! Reading and changing are always two permissions. One that does nothing yet is
//! listed as not supported: a module may ask for it and is never given it.

use reqwest::Method;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Node,
    Packages,
    Files,
    Network,
    Device,
    System,
    Own,
}

#[derive(Debug, Serialize)]
pub struct About {
    pub id: Permission,
    pub group: Group,
    pub title: &'static str,
    pub detail: &'static str,
    /// It can lose the person's data or show what is private.
    pub danger: bool,
    pub supported: bool,
}

/// The variants, their names in a manifest and what is said about them, in the
/// order the person sees them.
macro_rules! standard {
    ($($variant:ident $name:literal $group:ident $danger:ident $supported:ident $title:literal $detail:literal;)*) => {
        /// What a module may ask for. Asking gives nothing: the person switches
        /// each on by itself (`grants`). A name this client does not know fails
        /// to parse, so a module never runs with less than it asked for without
        /// saying so.
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
        pub enum Permission {
            $(#[serde(rename = $name)] $variant,)*
        }

        pub const STANDARD: &[About] = &[$(About {
            id: Permission::$variant,
            group: Group::$group,
            title: $title,
            detail: $detail,
            danger: standard!($danger),
            supported: standard!($supported),
        },)*];
    };
    (danger) => { true };
    (plain) => { false };
    (works) => { true };
    // Nothing behind it on iOS, which the client is not built for.
    (not_ios) => { cfg!(not(target_os = "ios")) };
    (later) => { false };
}

standard! {
    NodeRead "node.read" Node plain works
        "Читать данные узла"
        "Только в разделах, которые модуль заявил. Мастер-токен модуль не видит.";
    NodeWrite "node.write" Node danger works
        "Менять данные узла"
        "Создавать, изменять и удалять от вашего имени, только в заявленных разделах.";
    PackagesRead "packages.read" Packages plain works
        "Смотреть пакеты NSP"
        "Список всех пакетов в клиенте и их файлы. Запечатанные остаются зашифрованными.";
    PackagesAdd "packages.add" Packages plain works
        "Добавлять пакеты NSP"
        "Заменить уже имеющийся пакет новой версией можно только вместе с разрешением удалять.";
    PackagesDelete "packages.delete" Packages danger works
        "Удалять пакеты NSP"
        "Любые пакеты в клиенте. Удалённое не вернуть.";
    FilesRead "files.read" Files plain works
        "Читать файлы"
        "Только в папках, которые вы сами выберете для модуля.";
    FilesWrite "files.write" Files danger works
        "Менять и удалять файлы"
        "Только в папках, которые вы сами выберете для модуля. Удалённое не вернуть.";
    Web "web" Network plain works
        "Открывать сайты"
        "Окно с сайтами из интернета. Содержимое сайтов модуль не видит, но знает их адреса и может передать в адресе то, что ему доступно.";
    Internet "internet" Network danger works
        "Обращаться к своим адресам"
        "Запросы в интернет без окна, только к адресам, которые модуль заявил.";
    Lan "lan" Network danger works
        "Видеть локальную сеть"
        "Находить в вашей сети устройства с этим же модулем и обмениваться с ними сообщениями, после того как вы сверите код.";
    Microphone "microphone" Device danger works
        "Слушать микрофон"
        "Только пока модуль открыт на экране.";
    Camera "camera" Device danger works
        "Снимать камерой"
        "Только пока модуль открыт на экране.";
    Location "location" Device danger works
        "Знать, где вы находитесь"
        "Только пока модуль открыт на экране.";
    Notifications "notifications" System plain works
        "Показывать уведомления"
        "От имени клиента, с названием модуля.";
    ClipboardRead "clipboard.read" System danger works
        "Читать буфер обмена"
        "Только пока модуль открыт на экране. Там могут оказаться пароли и чужие сообщения.";
    ClipboardWrite "clipboard.write" System plain works
        "Писать в буфер обмена"
        "Заменяет то, что вы скопировали.";
    Background "background" System plain not_ios
        "Работать в фоне"
        "Скрытая копия модуля работает, пока работает клиент, и когда модуль закрыт; на телефоне — с уведомлением. Камеры, микрофона, места и буфера обмена у неё нет.";
    Storage "storage" Own plain works
        "Хранить свои данные"
        "Записи модуля на этом устройстве, до 256 МиБ. Данные других модулей ему не видны.";
    Sync "sync" Own plain works
        "Синхронизировать свои данные"
        "Записи модуля хранятся и на вашем узле, без шифрования, и появляются на других ваших устройствах. Делает это сам клиент: доступа к узлу модуль не получает.";
}

impl Permission {
    pub fn about(self) -> &'static About {
        // The macro writes both in one order.
        &STANDARD[self as usize]
    }
}

/// What a request takes, by its method and its path after `/_client/`. The one
/// place that decides it: `api::handle` asks before it looks at anything else,
/// and a request missing here does not exist. The microphone, the camera and the
/// location have no request: the view and the `Permissions-Policy` header give
/// them. `background` has none either: the client starts the hidden copy.
pub fn needed(method: &Method, parts: &[&str]) -> Option<&'static [Permission]> {
    use Permission as P;
    let reads = *method == Method::GET || *method == Method::HEAD;
    Some(match parts {
        ["v1", "module"] => &[],
        ["v1", "records", ..] => &[P::Storage],
        ["v1", "sync"] | ["v1", "sync", "lost"] => &[P::Storage, P::Sync],
        ["v1", "web"] => &[P::Web],
        // Its own packages only, which it made of what the sites gave.
        ["v1", "web", "downloads"] => &[P::Web, P::PackagesAdd],
        // Choosing a folder, or forgetting it, changes no file.
        ["v1", "folders"] => &[P::FilesRead],
        ["v1", "folders", _] if reads || *method == Method::DELETE => &[P::FilesRead],
        ["v1", "folders", ..] if reads => &[P::FilesRead],
        ["v1", "folders", ..] => &[P::FilesWrite],
        ["v1", "packages", ..] if reads => &[P::PackagesRead],
        ["v1", "packages"] => &[P::PackagesAdd],
        ["v1", "packages", ..] => &[P::PackagesDelete],
        ["v1", "node", ..] if reads => &[P::NodeRead],
        ["v1", "node", ..] => &[P::NodeWrite],
        ["v1", "transfer", "download"] => &[P::NodeRead, P::FilesWrite],
        ["v1", "transfer", "upload"] => &[P::FilesRead, P::NodeWrite],
        ["v1", "clipboard"] if reads => &[P::ClipboardRead],
        ["v1", "clipboard"] => &[P::ClipboardWrite],
        ["v1", "notifications"] => &[P::Notifications],
        ["v1", "internet"] => &[P::Internet],
        ["v1", "lan", ..] => &[P::Lan],
        _ => return None,
    })
}

/// The whole standard, for the settings.
#[tauri::command]
pub fn module_permissions() -> &'static [About] {
    STANDARD
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_permission_finds_its_own_line() {
        for about in STANDARD {
            assert_eq!(about.id.about().id, about.id);
            let name = serde_json::to_value(about.id).unwrap();
            let again: Permission = serde_json::from_value(name).unwrap();
            assert_eq!(again, about.id);
        }
    }

    #[test]
    fn reading_never_covers_a_change() {
        use Permission as P;
        let reading = [P::NodeRead, P::PackagesRead, P::FilesRead, P::ClipboardRead];
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            for parts in [
                &["v1", "node", "api", "x"][..],
                &["v1", "packages"],
                &["v1", "packages", "id"],
                &["v1", "folders", "id", "file"],
                &["v1", "clipboard"],
            ] {
                let needed = needed(&method, parts).unwrap();
                assert!(
                    needed.iter().any(|one| !reading.contains(one)),
                    "{method} {parts:?}"
                );
            }
        }
        assert_eq!(
            needed(&Method::POST, &["v1", "folders", "id"]),
            Some(&[P::FilesWrite][..])
        );
    }

    #[test]
    fn what_is_not_supported_opens_nothing() {
        let paths: [&[&str]; 16] = [
            &["v1", "module"],
            &["v1", "records", "c"],
            &["v1", "sync"],
            &["v1", "web"],
            &["v1", "web", "downloads"],
            &["v1", "folders"],
            &["v1", "folders", "id", "file"],
            &["v1", "packages"],
            &["v1", "node"],
            &["v1", "transfer", "download"],
            &["v1", "transfer", "upload"],
            &["v1", "clipboard"],
            &["v1", "notifications"],
            &["v1", "internet"],
            &["v1", "lan"],
            &["v1", "lan", "messages"],
        ];
        for parts in paths {
            for method in [Method::GET, Method::POST] {
                let needed = needed(&method, parts).unwrap();
                assert!(needed.iter().all(|one| one.about().supported));
            }
        }
        assert!(needed(&Method::GET, &["v1", "camera"]).is_none());
    }
}
