//! Dataset manifest: the only datasets the training pipeline may
//! touch, each with an explicit license. Commercial use requires an
//! allowlisted license AND `license_verified: true` (a human checked
//! the dataset card). The downloader refuses anything else.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetEntry {
    pub name: String,
    pub source: String, // "huggingface" | "kaggle"
    pub id: String,
    pub languages: Vec<String>,
    pub task: String, // "stt" | "tts" | "intent" | "eval"
    pub license: String,
    pub license_verified: bool,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub datasets: Vec<DatasetEntry>,
}

const COMMERCIAL_LICENSES: &[&str] = &[
    "mit",
    "apache-2.0",
    "cc-by-4.0",
    "cc-by-3.0",
    "cc0-1.0",
    "cc-by-sa-4.0",
];

impl DatasetEntry {
    pub fn commercial_use_allowed(&self) -> bool {
        self.license_verified && COMMERCIAL_LICENSES.contains(&self.license.to_lowercase().as_str())
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ManifestError {
    #[error("manifest parse failed: {0}")]
    Parse(String),
    #[error("dataset {0} has no license declared")]
    MissingLicense(String),
    #[error("dataset {0} declares no languages")]
    MissingLanguages(String),
    #[error("dataset {0} not found in manifest")]
    NotFound(String),
    #[error("dataset {0} is not cleared for commercial use (license {1}, verified={2})")]
    NotCleared(String, String, bool),
}

impl Manifest {
    pub fn parse(json: &str) -> Result<Self, ManifestError> {
        let manifest: Manifest =
            serde_json::from_str(json).map_err(|e| ManifestError::Parse(e.to_string()))?;
        for d in &manifest.datasets {
            if d.license.trim().is_empty() {
                return Err(ManifestError::MissingLicense(d.name.clone()));
            }
            if d.languages.is_empty() {
                return Err(ManifestError::MissingLanguages(d.name.clone()));
            }
        }
        Ok(manifest)
    }

    /// Gate used by the downloader before fetching anything.
    pub fn require_commercial(&self, name: &str) -> Result<&DatasetEntry, ManifestError> {
        let entry = self
            .datasets
            .iter()
            .find(|d| d.name == name)
            .ok_or_else(|| ManifestError::NotFound(name.into()))?;
        if entry.commercial_use_allowed() {
            Ok(entry)
        } else {
            Err(ManifestError::NotCleared(
                entry.name.clone(),
                entry.license.clone(),
                entry.license_verified,
            ))
        }
    }

    pub fn cleared(&self) -> Vec<&DatasetEntry> {
        self.datasets
            .iter()
            .filter(|d| d.commercial_use_allowed())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "datasets": [
        {"name":"common-voice","source":"huggingface","id":"mozilla-foundation/common_voice_17_0","languages":["hi-IN","te-IN"],"task":"stt","license":"CC0-1.0","license_verified":true,"notes":""},
        {"name":"mystery","source":"kaggle","id":"someone/mystery","languages":["hi-IN"],"task":"stt","license":"unknown","license_verified":false,"notes":""},
        {"name":"nc-set","source":"huggingface","id":"x/y","languages":["en-IN"],"task":"eval","license":"CC-BY-NC-4.0","license_verified":true,"notes":""}
      ]
    }"#;

    #[test]
    fn commercial_gate() {
        let m = Manifest::parse(SAMPLE).unwrap();
        assert!(m.require_commercial("common-voice").is_ok());
        assert!(matches!(
            m.require_commercial("mystery"),
            Err(ManifestError::NotCleared(_, _, false))
        ));
        assert!(m.require_commercial("nc-set").is_err()); // NC license refused
        assert!(matches!(
            m.require_commercial("nope"),
            Err(ManifestError::NotFound(_))
        ));
        assert_eq!(m.cleared().len(), 1);
    }

    #[test]
    fn missing_license_rejected() {
        let bad = r#"{"datasets":[{"name":"x","source":"huggingface","id":"a/b","languages":["hi-IN"],"task":"stt","license":"","license_verified":false,"notes":""}]}"#;
        assert!(matches!(
            Manifest::parse(bad),
            Err(ManifestError::MissingLicense(_))
        ));
    }

    #[test]
    fn repo_manifest_is_valid() {
        let json = include_str!("../../../training/datasets.json");
        let m = Manifest::parse(json).unwrap();
        assert!(!m.datasets.is_empty());
        // Every cleared dataset must be verified + allowlisted.
        for d in m.cleared() {
            assert!(d.license_verified, "{}", d.name);
        }
    }
}
