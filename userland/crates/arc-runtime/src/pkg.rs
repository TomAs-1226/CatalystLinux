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

/// Hardware a program says it uses, shown before it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
                        if let Some(p) = HardwarePerm::from_name(word) {
                            if !m.hardware.contains(&p) {
                                m.hardware.push(p);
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
        let hw: Vec<&str> = self.hardware.iter().map(|p| p.name()).collect();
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
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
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
        let files = appkg::unpack(package).map_err(Error::pkg)?;
        let manifest_text = files
            .iter()
            .find(|(p, ..)| p == MANIFEST)
            .map(|(_, d, _)| String::from_utf8_lossy(d).into_owned())
            .ok_or_else(|| Error::pkg("no `arc` manifest inside"))?;
        let manifest = ArcManifest::parse(&manifest_text);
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
