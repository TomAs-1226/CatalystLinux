//! The `.arc` package: a manifest + an instruction script + optional
//! resources, as a gzipped tar, Ed25519-signed — reusing `appkg`'s archive
//! and signature code rather than rewriting it.

use std::path::PathBuf;

use crate::{Error, Result};

/// The manifest's file name inside a package.
pub const MANIFEST: &str = "arc";
/// The script run when the manifest says nothing.
pub const DEFAULT_ENTRY: &str = "main.arc";
/// The largest package the runtime will open.
pub const PACKAGE_MAX: u64 = appkg::PACKAGE_MAX;

/// Hardware a program says it uses, shown before it runs. Ordered as
/// declared, so a manifest's list sorts the same way every time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HardwarePerm {
    Imu,
    Flow,
    Can,
    Uart,
    Gpio,
    Adc,
    Led,
    Pwm,
    Record,
}

impl HardwarePerm {
    pub const ALL: [HardwarePerm; 9] = [
        HardwarePerm::Imu,
        HardwarePerm::Flow,
        HardwarePerm::Can,
        HardwarePerm::Uart,
        HardwarePerm::Gpio,
        HardwarePerm::Adc,
        HardwarePerm::Led,
        HardwarePerm::Pwm,
        HardwarePerm::Record,
    ];

    pub fn name(self) -> &'static str {
        match self {
            HardwarePerm::Imu => "imu",
            HardwarePerm::Flow => "flow",
            HardwarePerm::Can => "can",
            HardwarePerm::Uart => "uart",
            HardwarePerm::Gpio => "gpio",
            HardwarePerm::Adc => "adc",
            HardwarePerm::Led => "led",
            HardwarePerm::Pwm => "pwm",
            HardwarePerm::Record => "record",
        }
    }

    pub fn from_name(name: &str) -> Option<HardwarePerm> {
        HardwarePerm::ALL.into_iter().find(|p| p.name() == name.trim())
    }
}

/// The `arc` file of a package, read.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ArcManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The `.arc` script to run, `main.arc` when empty.
    pub entry: String,
    /// The oldest runtime version it runs on.
    pub needs: String,
    pub hardware: Vec<HardwarePerm>,
    /// Words in `hardware =` that name no [`HardwarePerm`], as written. Kept
    /// so the error can name them: [`ArcManifest::check`], [`ArcPackage::pack`]
    /// and [`ArcPackage::load`] refuse a manifest with any.
    pub unknown_hardware: Vec<String>,
    pub author: String,
    pub licence: String,
    pub about: String,
    /// Keys from a later format, kept not an error.
    pub unknown: Vec<String>,
}

impl ArcManifest {
    /// Read a manifest (`key = value` lines).
    pub fn parse(text: &str) -> ArcManifest {
        let mut m = ArcManifest::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "id" => m.id = value.to_owned(),
                "name" => m.name = value.to_owned(),
                "version" => m.version = value.to_owned(),
                "entry" => m.entry = value.to_owned(),
                "needs" => m.needs = value.to_owned(),
                "hardware" => {
                    for word in value.split([',', ' ']).filter(|w| !w.trim().is_empty()) {
                        match HardwarePerm::from_name(word) {
                            Some(p) => {
                                if !m.hardware.contains(&p) {
                                    m.hardware.push(p);
                                }
                            }
                            None => {
                                let word = word.trim().to_owned();
                                if !m.unknown_hardware.contains(&word) {
                                    m.unknown_hardware.push(word);
                                }
                            }
                        }
                    }
                    m.hardware.sort();
                }
                "author" => m.author = value.to_owned(),
                "licence" | "license" => m.licence = value.to_owned(),
                "about" => m.about = value.to_owned(),
                other => m.unknown.push(other.to_owned()),
            }
        }
        m
    }

    /// Write the manifest out in a fixed order.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut line = |k: &str, v: &str| {
            if !v.is_empty() {
                out.push_str(&format!("{k} = {v}\n"));
            }
        };
        line("id", &self.id);
        line("name", &self.name);
        line("version", &self.version);
        line("entry", &self.entry);
        line("needs", &self.needs);
        // Unknown words are written back too, so a round trip never drops one
        // silently; `check` is what refuses them.
        let hw: Vec<&str> = self
            .hardware
            .iter()
            .map(|p| p.name())
            .chain(self.unknown_hardware.iter().map(String::as_str))
            .collect();
        line("hardware", &hw.join(", "));
        line("author", &self.author);
        line("licence", &self.licence);
        line("about", &self.about);
        out
    }

    /// Whether the manifest is fit to sign: every field whole.
    pub fn check(&self) -> std::result::Result<(), Vec<String>> {
        let mut problems = Vec::new();
        if !appkg::valid_id(&self.id) {
            problems.push("id: letters, digits and dashes, at most 40".to_owned());
        }
        if self.name.trim().is_empty() {
            problems.push("name: missing".to_owned());
        }
        if !appkg::valid_version(&self.version) {
            problems.push("version: dotted numbers, as 1.0.0".to_owned());
        }
        if !self.entry.is_empty() && !self.entry.ends_with(".arc") {
            problems.push("entry: should end in .arc".to_owned());
        }
        if !self.needs.is_empty() && !appkg::valid_version(&self.needs) {
            problems.push("needs: a version, as 0.1.0".to_owned());
        }
        // `render` writes one `key = value` line per field: a line break in a
        // value would smuggle in a second key (`name = x\nid = other`).
        for (key, value) in [
            ("id", &self.id),
            ("name", &self.name),
            ("version", &self.version),
            ("entry", &self.entry),
            ("needs", &self.needs),
            ("author", &self.author),
            ("licence", &self.licence),
            ("about", &self.about),
        ] {
            if value.contains(['\n', '\r']) {
                problems.push(format!("{key}: must be one line"));
            }
        }
        problems.extend(self.hardware_problems());
        if self.entry == MANIFEST {
            problems.push(format!("entry: `{MANIFEST}` is the manifest's own name"));
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }
}

impl ArcManifest {
    /// One message per `hardware =` word that names no permission, saying which
    /// ones exist. A misspelt permission (`imu, cann`) would otherwise leave the
    /// program without the hardware it needs, or show the wrong list before it
    /// runs, so it is an error, not a word skipped.
    pub fn hardware_problems(&self) -> Vec<String> {
        let known: Vec<&str> = HardwarePerm::ALL.iter().map(|p| p.name()).collect();
        self.unknown_hardware
            .iter()
            .map(|w| format!("hardware: unknown permission `{w}` (known: {})", known.join(", ")))
            .collect()
    }

    /// `Err` naming every unknown hardware permission, if there is one.
    fn require_known_hardware(&self) -> Result<()> {
        let problems = self.hardware_problems();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error::pkg(problems.join("; ")))
        }
    }
}

/// What is signed for a package: which program, which version, which bytes.
pub fn statement(id: &str, version: &str, sha256: &str) -> String {
    format!(
        "catalyst-arc 1\nid {id}\nversion {version}\nsha256 {}\n",
        sha256.to_ascii_lowercase()
    )
}

/// The keys this board trusts to sign packages, read from files and folders
/// of them — `appkg`'s own function, unchanged.
pub fn trusted_keys(paths: &[PathBuf]) -> Vec<String> {
    appkg::trusted_keys(paths)
}

/// A package in memory: its manifest, its script, its extra files.
#[derive(Clone, Debug, PartialEq)]
pub struct ArcPackage {
    pub manifest: ArcManifest,
    /// The instruction script (the manifest's `entry`).
    pub script: String,
    /// Other files carried along (calibration, config), path -> bytes.
    pub resources: Vec<(String, Vec<u8>)>,
}

impl ArcPackage {
    /// Pack into the `.arc` bytes (gzipped tar).
    pub fn pack(&self) -> Result<Vec<u8>> {
        self.manifest.require_known_hardware()?;
        let entry = if self.manifest.entry.is_empty() {
            DEFAULT_ENTRY
        } else {
            &self.manifest.entry
        };
        let mut entries = vec![
            appkg::Entry {
                path: MANIFEST.to_owned(),
                data: self.manifest.render().into_bytes(),
                executable: false,
            },
            appkg::Entry {
                path: entry.to_owned(),
                data: self.script.clone().into_bytes(),
                executable: false,
            },
        ];
        for (path, data) in &self.resources {
            // A resource under the manifest's or the script's name would make
            // two archive members with one name; `load` would keep only one.
            if path == MANIFEST || path == entry {
                return Err(Error::pkg(format!("resource `{path}` clashes with the package's own file")));
            }
            entries.push(appkg::Entry {
                path: path.clone(),
                data: data.clone(),
                executable: false,
            });
        }
        appkg::pack(&entries).map_err(Error::pkg)
    }

    /// Open a package from its bytes.
    pub fn load(package: &[u8]) -> Result<ArcPackage> {
        if package.len() as u64 > PACKAGE_MAX {
            return Err(Error::pkg(format!(
                "{} bytes is larger than the {PACKAGE_MAX}-byte limit",
                package.len()
            )));
        }
        let files = appkg::unpack(package).map_err(Error::pkg)?;
        let manifest_text = files
            .iter()
            .find(|(p, ..)| p == MANIFEST)
            .map(|(_, d, _)| String::from_utf8_lossy(d).into_owned())
            .ok_or_else(|| Error::pkg("no `arc` manifest inside"))?;
        let manifest = ArcManifest::parse(&manifest_text);
        manifest.require_known_hardware()?;
        let entry = if manifest.entry.is_empty() {
            DEFAULT_ENTRY.to_owned()
        } else {
            manifest.entry.clone()
        };
        let mut script = None;
        let mut resources = Vec::new();
        for (path, data, _exe) in files {
            if path == MANIFEST {
                continue;
            }
            if path == entry {
                script = Some(String::from_utf8_lossy(&data).into_owned());
            } else {
                resources.push((path, data));
            }
        }
        let script = script.ok_or_else(|| Error::pkg(format!("the package has no `{entry}` script")))?;
        Ok(ArcPackage { manifest, script, resources })
    }

    /// The package's SHA-256, hex.
    pub fn sha256(&self) -> Result<String> {
        Ok(appkg::sha256_hex(&self.pack()?))
    }

    /// Sign this package with a 32-byte Ed25519 seed (hex).
    pub fn sign(&self, seed_hex: &str) -> Result<String> {
        appkg::sign(
            statement(&self.manifest.id, &self.manifest.version, &self.sha256()?).as_bytes(),
            seed_hex,
        )
        .map_err(Error::pkg)
    }

    /// Which trusted key signed these package bytes, if one did.
    pub fn signed_by(package: &[u8], id: &str, version: &str, signature: &str, keys: &[String]) -> Option<String> {
        let sha = appkg::sha256_hex(package);
        keys.iter()
            .find(|k| appkg::verify(statement(id, version, &sha).as_bytes(), signature, k))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> ArcManifest {
        ArcManifest::parse(
            "id = imu-broadcast\nname = IMU\nversion = 1.0.0\nhardware = record, can, imu, can\n\
             future = 1\n",
        )
    }

    #[test]
    fn hardware_is_deduplicated_and_sorted() {
        // This is what needed `HardwarePerm: Ord`.
        let m = manifest();
        assert_eq!(m.hardware, vec![HardwarePerm::Imu, HardwarePerm::Can, HardwarePerm::Record]);
        assert_eq!(m.unknown, vec!["future".to_owned()]);
        assert!(m.check().is_ok());
    }

    #[test]
    fn an_unknown_hardware_permission_is_an_error() {
        let m = ArcManifest::parse(
            "id = x\nname = X\nversion = 1.0.0\nhardware = imu, cann, telepathy, cann\n",
        );
        // The known ones still parse; the unknown ones are kept, once each.
        assert_eq!(m.hardware, vec![HardwarePerm::Imu]);
        assert_eq!(m.unknown_hardware, vec!["cann".to_owned(), "telepathy".to_owned()]);
        let problems = m.check().unwrap_err();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("unknown permission `cann`"), "{problems:?}");
        assert!(problems[0].contains("known: imu, flow, can"), "{problems:?}");
        assert!(problems[1].contains("`telepathy`"), "{problems:?}");
        // Rendering keeps the word, so the error survives a round trip.
        assert_eq!(ArcManifest::parse(&m.render()).unknown_hardware, m.unknown_hardware);

        // Packing refuses it, and so does loading a package someone else packed.
        let pkg = ArcPackage { manifest: m.clone(), script: "halt\n".to_owned(), resources: vec![] };
        let err = pkg.pack().unwrap_err().to_string();
        assert!(err.contains("unknown permission `cann`"), "{err}");
        let bytes = appkg::pack(&[
            appkg::Entry { path: MANIFEST.to_owned(), data: m.render().into_bytes(), executable: false },
            appkg::Entry { path: DEFAULT_ENTRY.to_owned(), data: b"halt\n".to_vec(), executable: false },
        ])
        .unwrap();
        let err = ArcPackage::load(&bytes).unwrap_err().to_string();
        assert!(err.contains("unknown permission `telepathy`"), "{err}");
    }

    #[test]
    fn render_parses_back() {
        let m = manifest();
        let again = ArcManifest::parse(&m.render());
        assert_eq!(again.id, m.id);
        assert_eq!(again.hardware, m.hardware);
    }

    #[test]
    fn a_line_break_in_a_value_is_refused() {
        let mut m = manifest();
        m.name = "IMU\nid = someone-else".to_owned();
        let problems = m.check().unwrap_err();
        assert!(problems.iter().any(|p| p.starts_with("name")), "{problems:?}");
    }

    #[test]
    fn pack_load_round_trip() {
        let pkg = ArcPackage {
            manifest: manifest(),
            script: "halt\n".to_owned(),
            resources: vec![("res/calib.json".to_owned(), b"{}".to_vec())],
        };
        let bytes = pkg.pack().unwrap();
        assert_eq!(bytes, pkg.pack().unwrap(), "packing is reproducible");
        let back = ArcPackage::load(&bytes).unwrap();
        assert_eq!(back.script, pkg.script);
        assert_eq!(back.resources, pkg.resources);
        assert_eq!(back.manifest.hardware, pkg.manifest.hardware);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(ArcPackage::load(b"").is_err());
        assert!(ArcPackage::load(&[0x1f, 0x8b, 0, 1, 2, 3]).is_err());
        assert!(ArcPackage::load(&[0u8; 1024]).is_err());
    }

    #[test]
    fn a_resource_cannot_shadow_the_script() {
        let pkg = ArcPackage {
            manifest: manifest(),
            script: "halt\n".to_owned(),
            resources: vec![("main.arc".to_owned(), b"goto x".to_vec())],
        };
        assert!(pkg.pack().is_err());
    }

    #[test]
    fn sign_and_verify() {
        let pkg = ArcPackage { manifest: manifest(), script: "halt\n".to_owned(), resources: vec![] };
        let seed = "11".repeat(32);
        let public = appkg::public_of(&seed).unwrap();
        let sig = pkg.sign(&seed).unwrap();
        let bytes = pkg.pack().unwrap();
        let keys = vec![public.clone()];
        assert_eq!(ArcPackage::signed_by(&bytes, "imu-broadcast", "1.0.0", &sig, &keys), Some(public));
        // A different version, or other bytes, is not what was signed.
        assert_eq!(ArcPackage::signed_by(&bytes, "imu-broadcast", "1.0.1", &sig, &keys), None);
        let mut other = bytes.clone();
        other.push(0);
        assert_eq!(ArcPackage::signed_by(&other, "imu-broadcast", "1.0.0", &sig, &keys), None);
    }
}
