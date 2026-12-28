//! Whether a program may drive the real board: the signature policy.
//!
//! A package is signed with a detached signature next to it, `NAME.sig`
//! (the hex [`ArcPackage::sign`] / `arc-run sign` writes). On the board:
//!
//! | what | runs? | with which hardware |
//! |---|---|---|
//! | package, `.sig` verifies against a trusted key | yes | its manifest's `hardware =` |
//! | package, `.sig` present but does not verify | **never** (tampered or re-packed) | — |
//! | package, no `.sig` | only when unsigned programs are allowed | its manifest's `hardware =` |
//! | bare script (no manifest) | only when unsigned programs are allowed | what it uses, listed before it runs |
//!
//! Unsigned programs are allowed by `arc-run run --allow-unsigned`, or for
//! every run (the autorun service included) by the file
//! `/data/catalyst/arc-allow-unsigned` — a development switch, off on a
//! fresh card. Trusted keys are `/etc/catalyst/arc.pub` and
//! `/data/catalyst/arc-keys/*.pub` (see `docs/package-format.md`).

use crate::pkg::{ArcPackage, HardwarePerm};
use crate::program::Program;
use crate::{perm, Error, Result};

/// The board's trusted-key files and folder.
pub const KEY_PATHS: [&str; 2] = ["/etc/catalyst/arc.pub", "/data/catalyst/arc-keys"];
/// Its presence allows unsigned programs on every run.
pub const ALLOW_UNSIGNED_FILE: &str = "/data/catalyst/arc-allow-unsigned";

/// What a program is, once loaded.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// The script to run.
    pub program: Program,
    /// `name version` for a package; `None` for a bare script.
    pub title: Option<String>,
    /// What it may use.
    pub granted: Vec<HardwarePerm>,
    /// How it was trusted.
    pub trust: Trust,
}

/// How a program came to be trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Signed by this trusted key (hex).
    Signed(String),
    /// Unsigned, run because unsigned programs are allowed.
    Unsigned,
}

/// Load `bytes` (a package, by its gzip magic, or a bare script) and decide
/// whether it may run on the board. `signature` is the `.sig` file's text,
/// if there is one.
pub fn admit(bytes: &[u8], signature: Option<&str>, keys: &[String], allow_unsigned: bool) -> Result<Loaded> {
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        if signature.is_some() {
            return Err(Error::pkg("a bare script cannot be signed: pack it into a package"));
        }
        if !allow_unsigned {
            return Err(Error::pkg(format!(
                "a bare script is unsigned; the board runs only signed packages \
                 (allow unsigned programs with --allow-unsigned or {ALLOW_UNSIGNED_FILE})"
            )));
        }
        let program = Program::parse(&String::from_utf8_lossy(bytes))?;
        let granted = perm::perms_used(&program);
        return Ok(Loaded { program, title: None, granted, trust: Trust::Unsigned });
    }

    let pkg = ArcPackage::load(bytes)?;
    let title = format!("{} {}", pkg.manifest.name, pkg.manifest.version);
    let trust = match signature.map(str::trim) {
        Some(sig) => match ArcPackage::signed_by(bytes, &pkg.manifest.id, &pkg.manifest.version, sig, keys) {
            Some(key) => Trust::Signed(key),
            None if keys.is_empty() => {
                return Err(Error::pkg(format!(
                    "{title}: signed, but this board trusts no keys ({} / {}): add the signer's .pub",
                    KEY_PATHS[0], KEY_PATHS[1]
                )))
            }
            None => {
                return Err(Error::pkg(format!(
                    "{title}: the signature does not verify against any trusted key \
                     (changed after signing, or signed by a key this board does not trust)"
                )))
            }
        },
        None if allow_unsigned => Trust::Unsigned,
        None => {
            return Err(Error::pkg(format!(
                "{title}: unsigned (no .sig next to it); the board runs only signed packages \
                 (allow unsigned programs with --allow-unsigned or {ALLOW_UNSIGNED_FILE})"
            )))
        }
    };
    let program = Program::parse(&pkg.script)?;
    perm::check_program(&program, &pkg.manifest.hardware)?;
    Ok(Loaded { program, title: Some(title), granted: pkg.manifest.hardware.clone(), trust })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pkg::ArcManifest;

    fn package(hardware: &str, script: &str) -> Vec<u8> {
        let manifest =
            ArcManifest::parse(&format!("id = blink\nname = Blink\nversion = 1.0.0\nhardware = {hardware}\n"));
        ArcPackage { manifest, script: script.to_owned(), resources: vec![] }.pack().unwrap()
    }

    fn sign(bytes: &[u8], seed: &str) -> String {
        let sha = appkg::sha256_hex(bytes);
        appkg::sign(crate::pkg::statement("blink", "1.0.0", &sha).as_bytes(), seed).unwrap()
    }

    #[test]
    fn a_signed_package_runs_with_its_manifest_hardware() {
        let seed = "22".repeat(32);
        let key = appkg::public_of(&seed).unwrap();
        let bytes = package("can, led", "write led.0 1\ncan_send 0x10 1\nhalt\n");
        let sig = sign(&bytes, &seed);
        let l = admit(&bytes, Some(&sig), std::slice::from_ref(&key), false).unwrap();
        assert_eq!(l.trust, Trust::Signed(key));
        assert_eq!(l.granted, vec![HardwarePerm::Can, HardwarePerm::Led]);
        assert_eq!(l.title.as_deref(), Some("Blink 1.0.0"));
    }

    #[test]
    fn a_bad_signature_never_runs_even_when_unsigned_is_allowed() {
        let seed = "22".repeat(32);
        let other = appkg::public_of(&"33".repeat(32)).unwrap();
        let bytes = package("can", "halt\n");
        let sig = sign(&bytes, &seed);
        let e = admit(&bytes, Some(&sig), &[other], true).unwrap_err().to_string();
        assert!(e.contains("does not verify"), "{e}");
        let e = admit(&bytes, Some(&sig), &[], true).unwrap_err().to_string();
        assert!(e.contains("trusts no keys"), "{e}");
        // Re-packed (different bytes) after signing.
        let changed = package("can", "halt\nhalt\n");
        let key = appkg::public_of(&seed).unwrap();
        assert!(admit(&changed, Some(&sig), &[key], true).is_err());
    }

    #[test]
    fn unsigned_needs_the_switch() {
        let bytes = package("can", "halt\n");
        let e = admit(&bytes, None, &[], false).unwrap_err().to_string();
        assert!(e.contains("unsigned") && e.contains("--allow-unsigned"), "{e}");
        assert_eq!(admit(&bytes, None, &[], true).unwrap().trust, Trust::Unsigned);

        let script = b"read yaw imu.yaw\nhalt\n";
        assert!(admit(script, None, &[], false).unwrap_err().to_string().contains("bare script"));
        let l = admit(script, None, &[], true).unwrap();
        assert_eq!((l.granted, l.title), (vec![HardwarePerm::Imu], None));
        assert!(admit(script, Some("00"), &[], true).is_err());
    }

    #[test]
    fn a_package_reaching_past_its_manifest_is_refused_even_signed() {
        let seed = "22".repeat(32);
        let key = appkg::public_of(&seed).unwrap();
        let bytes = package("led", "write led.0 1\ncan_send 0x10 1\nhalt\n");
        let sig = sign(&bytes, &seed);
        let e = admit(&bytes, Some(&sig), &[key], false).unwrap_err().to_string();
        assert!(e.contains("line 2: uses `can`"), "{e}");
    }
}
