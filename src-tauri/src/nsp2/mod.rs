pub mod crypto;
pub mod error;
pub mod index;
pub mod reader;
pub mod spec;
pub mod writer;
pub use error::{NspError, Result};
pub use index::{BlobMeta, EntryMeta, NspIndex, PackageMeta, RuntimeMeta};
pub use reader::{NspInspect, NspReader, UnlockedNsp};
pub use spec::{FLAG_PADDED, FLAG_SEALED, Footer, HEADER_SIZE, Header};
pub use writer::{NspWriter, rekey_nsp2};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use sha2::{Digest, Sha256};
    use std::{fs, io::Cursor};
    fn digest(b: &[u8]) -> String {
        format!("{:x}", Sha256::digest(b))
    }
    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures/nsp2")
            .join(name)
    }
    #[test]
    fn python_unsealed_golden() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/nsp2/nsp2_vectors.json"
        ))
        .unwrap();
        let mut n = NspReader::open(fixture("unsealed_sample.nsp"))
            .unwrap()
            .unlock(None)
            .unwrap();
        for e in v["entries"].as_array().unwrap() {
            let data = n.read_blob(e["url"].as_str().unwrap()).unwrap();
            assert_eq!(digest(&data), e["raw_sha256"].as_str().unwrap());
            assert_eq!(data.len() as u64, e["raw_len"].as_u64().unwrap());
        }
        let u = v["range_url"].as_str().unwrap();
        for r in v["ranges"].as_array().unwrap() {
            let b = n
                .read_range(
                    u,
                    r["start"].as_u64().unwrap(),
                    r["length"].as_u64().unwrap(),
                )
                .unwrap();
            assert_eq!(digest(&b), r["sha256"].as_str().unwrap());
        }
    }
    #[test]
    fn python_sealed_golden() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/nsp2/nsp2_vectors.json"
        ))
        .unwrap();
        let mut n = NspReader::open(fixture("sealed_sample.nsp"))
            .unwrap()
            .unlock(Some(v["passphrase"].as_str().unwrap()))
            .unwrap();
        for e in v["entries"].as_array().unwrap() {
            let data = n.read_blob(e["url"].as_str().unwrap()).unwrap();
            assert_eq!(digest(&data), e["raw_sha256"].as_str().unwrap());
            assert_eq!(data.len() as u64, e["raw_len"].as_u64().unwrap());
        }
        let u = v["range_url"].as_str().unwrap();
        for r in v["ranges"].as_array().unwrap() {
            let b = n
                .read_range(
                    u,
                    r["start"].as_u64().unwrap(),
                    r["length"].as_u64().unwrap(),
                )
                .unwrap();
            assert_eq!(digest(&b), r["sha256"].as_str().unwrap());
        }
    }
    #[test]
    fn rust_roundtrip_and_rekey() {
        for sealed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("sample.nsp");
            let pass = if sealed { Some("old-pass") } else { None };
            let mut w =
                NspWriter::with_options(&p, sealed, pass, Some(sealed), 16384, 1, 1, Some([7; 16]))
                    .unwrap();
            let data = (0..(3 * 65536 + 211))
                .map(|i| (i * 17 % 251) as u8)
                .collect::<Vec<_>>();
            w.add_bytes(
                "/a.bin",
                &data,
                "application/octet-stream",
                "asset",
                "content",
            )
            .unwrap();
            w.add_bytes(
                "/b.bin",
                &data,
                "application/octet-stream",
                "asset",
                "content",
            )
            .unwrap();
            w.add_bytes(
                "/empty",
                b"",
                "application/octet-stream",
                "asset",
                "content",
            )
            .unwrap();
            w.finish(serde_json::json!({"package_id":"test","runtime":{}}))
                .unwrap();
            let mut n = NspReader::open(&p).unwrap().unlock(pass).unwrap();
            assert_eq!(n.index.blobs.len(), 2);
            assert_eq!(n.read_blob("/a.bin").unwrap(), data);
            assert_eq!(n.read_blob("/empty").unwrap(), Vec::<u8>::new());
            assert_eq!(
                n.read_range("/a.bin", 65530, 131100).unwrap(),
                data[65530..196630]
            );
            if sealed {
                rekey_nsp2(&p, "old-pass", "new-pass").unwrap();
                assert!(matches!(
                    NspReader::open(&p).unwrap().unlock(Some("old-pass")),
                    Err(NspError::WrongPassphrase)
                ));
                let mut n = NspReader::open(&p)
                    .unwrap()
                    .unlock(Some("new-pass"))
                    .unwrap();
                assert_eq!(
                    n.read_range("/a.bin", 65530, 131100).unwrap(),
                    data[65530..196630]
                );
            }
        }
    }
    fn nfc_vectors() -> Value {
        let v: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/nsp2/nsp2_vectors.json"
        ))
        .unwrap();
        v["nfc"].clone()
    }
    fn assert_nfc_entries(file: &str, pass: &str, v: &Value) {
        let mut n = NspReader::open(fixture(file))
            .unwrap()
            .unlock(Some(pass))
            .unwrap();
        for e in v["entries"].as_array().unwrap() {
            let data = n.read_blob(e["url"].as_str().unwrap()).unwrap();
            assert_eq!(digest(&data), e["raw_sha256"].as_str().unwrap());
            assert_eq!(data.len() as u64, e["raw_len"].as_u64().unwrap());
        }
    }
    #[test]
    fn python_nfc_container_opens_with_either_spelling() {
        let v = nfc_vectors();
        let nfc = v["passphrase_nfc"].as_str().unwrap();
        let nfd = v["passphrase_nfd"].as_str().unwrap();
        assert_ne!(nfc, nfd);
        let file = v["canonical_file"].as_str().unwrap();
        assert_nfc_entries(file, nfc, &v);
        assert_nfc_entries(file, nfd, &v);
    }
    #[test]
    fn legacy_raw_nfd_container_still_opens_but_only_with_its_own_spelling() {
        let v = nfc_vectors();
        let file = v["legacy_nfd_file"].as_str().unwrap();
        assert_nfc_entries(file, v["passphrase_nfd"].as_str().unwrap(), &v);
        let wrong = NspReader::open(fixture(file))
            .unwrap()
            .unlock(Some(v["passphrase_nfc"].as_str().unwrap()));
        assert!(matches!(wrong, Err(NspError::WrongPassphrase)));
    }
    #[test]
    fn nfc_fixtures_match_the_python_bytes() {
        let v = nfc_vectors();
        for (file, hash) in [
            ("canonical_file", "canonical_sha256"),
            ("legacy_nfd_file", "legacy_nfd_sha256"),
        ] {
            let bytes = fs::read(fixture(v[file].as_str().unwrap())).unwrap();
            assert_eq!(digest(&bytes), v[hash].as_str().unwrap());
        }
    }
    #[test]
    fn rust_writer_normalizes_the_passphrase() {
        let v = nfc_vectors();
        let nfc = v["passphrase_nfc"].as_str().unwrap();
        let nfd = v["passphrase_nfd"].as_str().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("typed-nfd.nsp");
        let mut w =
            NspWriter::with_options(&p, true, Some(nfd), Some(true), 16384, 1, 1, Some([3; 16]))
                .unwrap();
        w.add_bytes("/a.txt", b"hello", "text/plain", "text", "content")
            .unwrap();
        w.finish(serde_json::json!({"package_id":"nfc","runtime":{}}))
            .unwrap();
        for pass in [nfc, nfd] {
            let mut n = NspReader::open(&p).unwrap().unlock(Some(pass)).unwrap();
            assert_eq!(n.read_blob("/a.txt").unwrap(), b"hello");
        }
        assert!(matches!(
            NspReader::open(&p).unwrap().unlock(Some("nope")),
            Err(NspError::WrongPassphrase)
        ));
    }
    #[test]
    fn ascii_and_nfc_use_a_single_kdf_candidate() {
        use crate::nsp2::crypto::passphrase_bytes;
        let v = nfc_vectors();
        assert_eq!(
            passphrase_bytes(v["passphrase_nfd"].as_str().unwrap()).as_slice(),
            v["passphrase_nfc"].as_str().unwrap().as_bytes()
        );
        assert_eq!(passphrase_bytes("plain-ascii").as_slice(), b"plain-ascii");
    }
    #[test]
    fn nfc_marker_means_one_kdf_run_and_unmarked_means_two() {
        use crate::nsp2::crypto::passphrase_candidates;
        let v = nfc_vectors();
        let nfd = v["passphrase_nfd"].as_str().unwrap();
        // Marked slot: written under the NFC rule, so one Argon2 run whatever was typed.
        assert_eq!(passphrase_candidates(nfd, true).len(), 1);
        // Unmarked slot: may be raw-derived, so a non-NFC phrase tries both.
        assert_eq!(passphrase_candidates(nfd, false).len(), 2);
        // ASCII and NFC input never costs a second run.
        for pass in ["plain-ascii", v["passphrase_nfc"].as_str().unwrap()] {
            assert_eq!(passphrase_candidates(pass, true).len(), 1);
            assert_eq!(passphrase_candidates(pass, false).len(), 1);
        }
    }
    #[test]
    fn fixtures_carry_the_marker_exactly_where_the_rule_was_applied() {
        let v = nfc_vectors();
        let marked = |file: &str| {
            let reader = NspReader::open(fixture(file)).unwrap();
            let slots = crypto::KeySlots::parse(reader.raw_keyslots()).unwrap();
            slots.0.iter().all(|slot| slot.nfc_marked)
        };
        assert!(marked(v["canonical_file"].as_str().unwrap()));
        assert!(!marked(v["legacy_nfd_file"].as_str().unwrap()));
    }
    #[test]
    fn rust_writer_marks_its_slots() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("marked.nsp");
        let mut w =
            NspWriter::with_options(&p, true, Some("pw"), Some(true), 16384, 1, 1, Some([4; 16]))
                .unwrap();
        w.add_bytes("/a.txt", b"x", "text/plain", "text", "content")
            .unwrap();
        w.finish(serde_json::json!({"package_id":"m","runtime":{}}))
            .unwrap();
        let reader = NspReader::open(&p).unwrap();
        let slots = crypto::KeySlots::parse(reader.raw_keyslots()).unwrap();
        assert!(slots.0.iter().all(|slot| slot.nfc_marked));
    }
    #[test]
    fn an_unknown_pass_norm_is_refused_before_any_kdf() {
        let slot = |rule: serde_json::Value| {
            serde_json::json!({"slots":[{"type":"argon2id","pass_norm":rule,
                "kdf":{"version":19,"m_cost_kib":16384,"t_cost":1,"p_cost":1},
                "salt_b64":"AAAAAAAAAAAAAAAAAAAAAA","nonce_b64":"AAAAAAAAAAAAAAAA",
                "wrapped_dek_b64":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}]})
        };
        let parse = |value: serde_json::Value| {
            crypto::KeySlots::parse(&serde_json::to_vec(&value).unwrap())
        };
        assert!(parse(slot(serde_json::json!("nfc"))).is_ok());
        assert!(parse(slot(serde_json::Value::Null)).is_ok());
        assert!(parse(slot(serde_json::json!("nfkc"))).is_err());
        assert!(parse(slot(serde_json::json!(7))).is_err());
    }
    #[test]
    fn argon_limits_checked_before_kdf() {
        let v = serde_json::json!({"slots":[{"type":"argon2id","kdf":{"version":19,"m_cost_kib":4000000,"t_cost":1,"p_cost":1},"salt_b64":"AAAAAAAAAAAAAAAAAAAAAA","nonce_b64":"AAAAAAAAAAAAAAAA","wrapped_dek_b64":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}]});
        let b = serde_json::to_vec(&v).unwrap();
        assert!(matches!(
            crypto::KeySlots::parse(&b),
            Err(NspError::Argon2LimitExceeded)
        ));
    }
    #[test]
    fn rejects_header_and_footer_tampering() {
        let src = fixture("unsealed_sample.nsp");
        let dir = tempfile::tempdir().unwrap();
        for off in [0u64, 32] {
            let dst = dir.path().join(format!("bad-{off}.nsp"));
            let mut b = fs::read(&src).unwrap();
            let ix = b.len() - 72 + off as usize;
            b[ix] ^= 1;
            fs::write(&dst, b).unwrap();
            assert!(NspReader::open(dst).is_err());
        }
    }
}
