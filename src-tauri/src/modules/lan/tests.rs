use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::nsp_store;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/fixtures/nsp2")
        .join(name)
}

struct Device {
    service: LanService,
    data: tempfile::TempDir,
}

impl Device {
    async fn new() -> Self {
        let device = Self {
            service: LanService::default(),
            data: tempfile::tempdir().unwrap(),
        };
        device
            .service
            .start_on(device.data.path(), Ipv4Addr::LOCALHOST, false)
            .await
            .unwrap();
        device
    }

    fn address(&self) -> String {
        let running = self.service.running.lock().unwrap();
        format!("127.0.0.1:{}", running.as_ref().unwrap().port)
    }

    fn view(&self) -> View {
        self.service.status().session.unwrap_or_default()
    }

    fn packages(&self) -> usize {
        nsp_store::list_packages(self.data.path()).unwrap().len()
    }
}

async fn until(what: &str, condition: impl Fn() -> bool) {
    for _ in 0..500 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Two devices that have not confirmed anything yet.
async fn connected() -> (Device, Device) {
    let (a, b) = (Device::new().await, Device::new().await);
    a.service
        .connect(a.data.path(), &b.address())
        .await
        .unwrap();
    until("codes", || {
        !a.view().code.is_empty() && !b.view().code.is_empty()
    })
    .await;
    (a, b)
}

async fn paired() -> (Device, Device) {
    let (a, b) = connected().await;
    a.service.confirm();
    b.service.confirm();
    until("pairing", || a.view().paired && b.view().paired).await;
    (a, b)
}

fn import(device: &Device, name: &str) -> String {
    crate::downloads::import_nsp_file(device.data.path(), &fixture(name))
        .unwrap()
        .container_id
}

#[tokio::test]
async fn both_screens_show_the_same_code_and_both_must_confirm() {
    let (a, b) = connected().await;
    assert_eq!(a.view().code, b.view().code);
    assert_eq!(a.view().code.len(), 7);

    let id = import(&a, "unsealed_sample.nsp");
    a.service.confirm();
    until("one side", || a.view().confirmed).await;
    assert!(!a.view().paired);
    // One confirmation is not enough to move anything.
    a.service.send(id);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(b.view().incoming_offer.is_none());
    assert!(a.view().waiting_title.is_none());
}

/// The fixtures share one container id, so each gets its own pair of devices.
#[tokio::test]
async fn a_package_moves_only_after_the_receiver_accepts() {
    for (name, sealed) in [("unsealed_sample.nsp", false), ("sealed_sample.nsp", true)] {
        let (a, b) = paired().await;
        let id = import(&a, name);
        a.service.send(id.clone());
        until("offer", || b.view().incoming_offer.is_some()).await;
        assert_eq!(b.packages(), 0);
        if sealed {
            // A sealed package does not say what it is.
            assert_eq!(b.view().incoming_offer.unwrap().title, "Запечатанный пакет");
        }
        b.service.answer(true, None);
        until("delivery", || {
            a.view().notice.as_deref() == Some("Пакет передан")
        })
        .await;
        assert_eq!(b.packages(), 1);
        let sent = nsp_store::get_package(a.data.path(), &id).unwrap();
        let got = nsp_store::get_package(b.data.path(), &id).unwrap();
        assert_eq!(got.is_sealed, sealed);
        assert_eq!(
            std::fs::read(sent.file_path).unwrap(),
            std::fs::read(got.file_path).unwrap()
        );

        // Sending it again changes nothing on the other side.
        a.service.send(id);
        until("offer again", || b.view().incoming_offer.is_some()).await;
        b.service.answer(true, None);
        until("second delivery", || {
            b.view().notice.as_deref() == Some("Этот пакет уже есть в библиотеке")
        })
        .await;
        assert_eq!(b.packages(), 1);
    }
}

/// A file of several frames, to cross the chunking path.
#[tokio::test]
async fn a_large_package_arrives_whole() {
    let (a, b) = paired().await;
    let path = a.data.path().join("big.nsp");
    let data: Vec<u8> = (0..5_000_000_u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let mut writer =
        crate::nsp2::NspWriter::with_options(&path, false, None, None, 65_536, 1, 1, Some([9; 16]))
            .unwrap();
    writer
        .add_bytes(
            "/big.bin",
            &data,
            "application/octet-stream",
            "asset",
            "content",
        )
        .unwrap();
    writer
        .finish(serde_json::json!({"package_id": "big", "runtime": {}}))
        .unwrap();
    let id = crate::downloads::import_nsp_file(a.data.path(), &path)
        .unwrap()
        .container_id;
    a.service.send(id.clone());
    until("offer", || b.view().incoming_offer.is_some()).await;
    assert!(b.view().incoming_offer.unwrap().size > 200_000);
    b.service.answer(true, None);
    until("delivery", || b.packages() == 1).await;
    let got = nsp_store::get_package(b.data.path(), &id).unwrap();
    let mut reader = crate::nsp2::NspReader::open(got.file_path)
        .unwrap()
        .unlock(None)
        .unwrap();
    assert_eq!(reader.read_blob("/big.bin").unwrap(), data);
}

#[tokio::test]
async fn a_declined_package_leaves_nothing_behind() {
    let (a, b) = paired().await;
    a.service.send(import(&a, "unsealed_sample.nsp"));
    until("offer", || b.view().incoming_offer.is_some()).await;
    b.service.answer(false, None);
    until("refusal", || {
        a.view().notice.as_deref() == Some("Устройство отклонило пакет")
    })
    .await;
    assert_eq!(b.packages(), 0);
    let staging = b.data.path().join(STAGING_DIR);
    assert!(!staging.exists() || staging.read_dir().unwrap().next().is_none());
}

/// A folder with nested, empty and multi-frame files, plus a loose file.
#[tokio::test]
async fn files_and_folders_arrive_whole_and_in_shape() {
    let (a, b) = paired().await;
    assert!(a.view().peer_files && b.view().peer_files);
    let source = tempfile::tempdir().unwrap();
    let trip = source.path().join("Отпуск");
    std::fs::create_dir_all(trip.join("день 1")).unwrap();
    let big: Vec<u8> = (0..3_000_000_u32)
        .map(|i| (i.wrapping_mul(40_503) >> 7) as u8)
        .collect();
    std::fs::write(trip.join("день 1/видео.bin"), &big).unwrap();
    std::fs::write(trip.join("день 1/пусто"), b"").unwrap();
    std::fs::write(trip.join("заметки.txt"), b"hello").unwrap();
    let loose = source.path().join("loose.txt");
    std::fs::write(&loose, b"loose").unwrap();
    std::fs::write(source.path().join("empty-last"), b"").unwrap();

    a.service
        .send_files(files::collect(&[trip, loose, source.path().join("empty-last")]).unwrap());
    until("offer", || b.view().incoming_offer.is_some()).await;
    let offer = b.view().incoming_offer.unwrap();
    assert_eq!((offer.files, offer.size), (5, big.len() as u64 + 10));
    assert_eq!(offer.title, "5 файлов");
    assert_eq!(a.view().waiting_title.as_deref(), Some("5 файлов"));

    let inbox = tempfile::tempdir().unwrap();
    b.service
        .answer(true, Some(files::Target::Folder(inbox.path().into())));
    until("delivery", || {
        a.view().notice.as_deref() == Some("Файлы переданы")
    })
    .await;
    let root = inbox.path();
    assert_eq!(
        std::fs::read(root.join("Отпуск/день 1/видео.bin")).unwrap(),
        big
    );
    assert_eq!(
        std::fs::read(root.join("Отпуск/заметки.txt")).unwrap(),
        b"hello"
    );
    assert!(root.join("Отпуск/день 1/пусто").is_file());
    assert!(root.join("empty-last").is_file());
    assert_eq!(std::fs::read(root.join("loose.txt")).unwrap(), b"loose");
    assert!(
        b.view()
            .notice
            .unwrap()
            .starts_with("Получено «5 файлов»: 5 файлов")
    );
    // Files do not enter the package library.
    assert_eq!(b.packages(), 0);
    let staging = b.data.path().join(STAGING_DIR);
    assert!(staging.read_dir().unwrap().next().is_none());
}

#[tokio::test]
async fn declined_files_leave_nothing_behind() {
    let (a, b) = paired().await;
    let source = tempfile::tempdir().unwrap();
    std::fs::write(source.path().join("a.txt"), b"a").unwrap();
    a.service
        .send_files(files::collect(&[source.path().join("a.txt")]).unwrap());
    until("offer", || b.view().incoming_offer.is_some()).await;
    assert_eq!(b.view().incoming_offer.unwrap().title, "a.txt");
    b.service.answer(false, None);
    until("refusal", || {
        a.view().notice.as_deref() == Some("Устройство отклонило файлы")
    })
    .await;
    let staging = b.data.path().join(STAGING_DIR);
    assert!(!staging.exists() || staging.read_dir().unwrap().next().is_none());
}

#[tokio::test]
async fn closing_the_window_ends_the_session_on_both_sides() {
    let (a, b) = paired().await;
    a.service.stop();
    until("hang up", || b.service.status().session.is_none()).await;
    assert!(!a.service.status().enabled);
    assert!(b.service.status().notice.is_some());
}

#[tokio::test]
async fn a_second_caller_is_turned_away() {
    let (a, b) = paired().await;
    let c = Device::new().await;
    c.service
        .connect(c.data.path(), &b.address())
        .await
        .unwrap();
    until("rejection", || c.service.status().session.is_none()).await;
    assert!(a.view().paired && b.view().paired);
}

#[tokio::test]
async fn addresses_outside_the_network_are_refused() {
    let a = Device::new().await;
    assert!(
        a.service
            .connect(a.data.path(), "8.8.8.8:80")
            .await
            .is_err()
    );
    assert!(
        a.service
            .connect(a.data.path(), "example.org")
            .await
            .is_err()
    );
}

#[test]
fn the_code_depends_on_every_input() {
    let code = channel::pairing_code(b"t", b"a", b"b");
    assert_ne!(code, channel::pairing_code(b"u", b"a", b"b"));
    assert_ne!(code, channel::pairing_code(b"t", b"b", b"a"));
    assert_ne!(channel::commitment(b"a"), channel::commitment(b"b"));
}
