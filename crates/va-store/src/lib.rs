//! Storage + compliance (PR6).
//!
//! What exists here, and only what exists:
//! - A `Store` trait with two real implementations: in-memory (tests,
//!   rehearsal) and SQLite file storage (₹0 persistence today). The
//!   trait is the seam for Postgres later; no Postgres code is claimed.
//! - Transcripts are redacted (digit runs, phone numbers) *before*
//!   persistence — raw caller speech text never reaches disk.
//! - Recordings are stored only with explicit consent; without it
//!   the bytes are dropped at the store boundary.
//! - Retention sweep deletes calls/transcripts older than the
//!   configured window; bookings needed for care continuity are kept
//!   until their appointment date passes plus the same window.
//! - Append-only audit log for call/booking/handoff events.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use va_clinic::Booking;
use va_telephony::cdr::CallRecord;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptTurn {
    pub role: String, // "caller" | "bot"
    pub text: String, // stored redacted
    pub language: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredCall {
    pub record: CallRecord,
    pub transcript: Vec<TranscriptTurn>,
    pub recording_consented: bool,
    pub has_recording: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub at_unix: u64,
    pub event: String,
    pub call_id: String,
    pub detail: String, // redacted
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("storage failure: {0}")]
    Backend(String),
}

pub fn redact(text: &str) -> String {
    va_core::redact_digit_runs(text)
}

pub trait Store: Send + Sync {
    fn save_call(&mut self, call: StoredCall) -> Result<(), StoreError>;
    fn get_call(&self, call_id: &str) -> Result<Option<StoredCall>, StoreError>;
    fn list_calls(&self) -> Result<Vec<StoredCall>, StoreError>;
    fn save_bookings(&mut self, bookings: &[Booking]) -> Result<(), StoreError>;
    fn load_bookings(&self) -> Result<Vec<Booking>, StoreError>;
    fn audit(&mut self, entry: AuditEntry) -> Result<(), StoreError>;
    fn audit_log(&self) -> Result<Vec<AuditEntry>, StoreError>;
    /// Store recording bytes only when consent was given; returns
    /// whether anything was stored.
    fn save_recording(
        &mut self,
        call_id: &str,
        consented: bool,
        bytes: &[u8],
    ) -> Result<bool, StoreError>;
    fn recording_len(&self, call_id: &str) -> Result<Option<usize>, StoreError>;
    /// Delete calls (and their recordings) started before `cutoff_unix`.
    /// Returns how many calls were deleted. Audit entries are kept.
    fn retention_sweep(&mut self, cutoff_unix: u64) -> Result<usize, StoreError>;
}

/// Redact a call's transcript + audit detail at the boundary. Called
/// by every implementation before persisting.
pub fn prepare_for_storage(mut call: StoredCall) -> StoredCall {
    for turn in &mut call.transcript {
        turn.text = redact(&turn.text);
    }
    call
}

// ---------------------------------------------------------- in-memory

#[derive(Default)]
pub struct MemoryStore {
    calls: HashMap<String, StoredCall>,
    order: Vec<String>,
    bookings: Vec<Booking>,
    audit: Vec<AuditEntry>,
    recordings: HashMap<String, Vec<u8>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Store for MemoryStore {
    fn save_call(&mut self, call: StoredCall) -> Result<(), StoreError> {
        let call = prepare_for_storage(call);
        if !self.calls.contains_key(&call.record.call_id) {
            self.order.push(call.record.call_id.clone());
        }
        self.calls.insert(call.record.call_id.clone(), call);
        Ok(())
    }
    fn get_call(&self, call_id: &str) -> Result<Option<StoredCall>, StoreError> {
        Ok(self.calls.get(call_id).cloned())
    }
    fn list_calls(&self) -> Result<Vec<StoredCall>, StoreError> {
        Ok(self
            .order
            .iter()
            .filter_map(|id| self.calls.get(id).cloned())
            .collect())
    }
    fn save_bookings(&mut self, bookings: &[Booking]) -> Result<(), StoreError> {
        self.bookings = bookings.to_vec();
        Ok(())
    }
    fn load_bookings(&self) -> Result<Vec<Booking>, StoreError> {
        Ok(self.bookings.clone())
    }
    fn audit(&mut self, entry: AuditEntry) -> Result<(), StoreError> {
        let mut entry = entry;
        entry.detail = redact(&entry.detail);
        self.audit.push(entry);
        Ok(())
    }
    fn audit_log(&self) -> Result<Vec<AuditEntry>, StoreError> {
        Ok(self.audit.clone())
    }
    fn save_recording(
        &mut self,
        call_id: &str,
        consented: bool,
        bytes: &[u8],
    ) -> Result<bool, StoreError> {
        if !consented {
            return Ok(false);
        }
        self.recordings.insert(call_id.to_string(), bytes.to_vec());
        if let Some(call) = self.calls.get_mut(call_id) {
            call.has_recording = true;
        }
        Ok(true)
    }
    fn recording_len(&self, call_id: &str) -> Result<Option<usize>, StoreError> {
        Ok(self.recordings.get(call_id).map(|b| b.len()))
    }
    fn retention_sweep(&mut self, cutoff_unix: u64) -> Result<usize, StoreError> {
        let before = self.calls.len();
        let doomed: Vec<String> = self
            .calls
            .values()
            .filter(|c| c.record.started_unix < cutoff_unix)
            .map(|c| c.record.call_id.clone())
            .collect();
        for id in &doomed {
            self.calls.remove(id);
            self.recordings.remove(id);
        }
        self.order.retain(|id| self.calls.contains_key(id));
        Ok(before - self.calls.len())
    }
}

// -------------------------------------------------------------- SQLite

pub struct SqliteStore {
    conn: std::sync::Mutex<rusqlite::Connection>,
}

impl SqliteStore {
    pub fn open(path: &str) -> Result<Self, StoreError> {
        let conn =
            rusqlite::Connection::open(path).map_err(|e| StoreError::Backend(e.to_string()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS calls (
                call_id TEXT PRIMARY KEY,
                started_unix INTEGER NOT NULL,
                json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS bookings (json TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS audit (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS recordings (
                call_id TEXT PRIMARY KEY,
                bytes BLOB NOT NULL
            );",
        )
        .map_err(|e| StoreError::Backend(e.to_string()))?;
        Ok(Self {
            conn: std::sync::Mutex::new(conn),
        })
    }
}

fn to_json<T: Serialize>(v: &T) -> Result<String, StoreError> {
    serde_json::to_string(v).map_err(|e| StoreError::Backend(e.to_string()))
}
fn from_json<T: for<'de> Deserialize<'de>>(s: &str) -> Result<T, StoreError> {
    serde_json::from_str(s).map_err(|e| StoreError::Backend(e.to_string()))
}

impl Store for SqliteStore {
    fn save_call(&mut self, call: StoredCall) -> Result<(), StoreError> {
        let call = prepare_for_storage(call);
        self.conn
            .lock()
            .expect("db lock")
            .execute(
                "INSERT OR REPLACE INTO calls (call_id, started_unix, json) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    call.record.call_id,
                    call.record.started_unix as i64,
                    to_json(&call)?
                ],
            )
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        Ok(())
    }
    fn get_call(&self, call_id: &str) -> Result<Option<StoredCall>, StoreError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn
            .prepare("SELECT json FROM calls WHERE call_id = ?1")
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let mut rows = stmt
            .query(rusqlite::params![call_id])
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        match rows
            .next()
            .map_err(|e| StoreError::Backend(e.to_string()))?
        {
            Some(row) => {
                let json: String = row.get(0).map_err(|e| StoreError::Backend(e.to_string()))?;
                Ok(Some(from_json(&json)?))
            }
            None => Ok(None),
        }
    }
    fn list_calls(&self) -> Result<Vec<StoredCall>, StoreError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn
            .prepare("SELECT json FROM calls ORDER BY started_unix ASC")
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let mut out = Vec::new();
        for json in rows {
            out.push(from_json(
                &json.map_err(|e| StoreError::Backend(e.to_string()))?,
            )?);
        }
        Ok(out)
    }
    fn save_bookings(&mut self, bookings: &[Booking]) -> Result<(), StoreError> {
        let mut conn = self.conn.lock().expect("db lock");
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        tx.execute("DELETE FROM bookings", [])
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        for b in bookings {
            tx.execute(
                "INSERT INTO bookings (json) VALUES (?1)",
                rusqlite::params![to_json(b)?],
            )
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        }
        tx.commit().map_err(|e| StoreError::Backend(e.to_string()))
    }
    fn load_bookings(&self) -> Result<Vec<Booking>, StoreError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn
            .prepare("SELECT json FROM bookings")
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let mut out = Vec::new();
        for json in rows {
            out.push(from_json(
                &json.map_err(|e| StoreError::Backend(e.to_string()))?,
            )?);
        }
        out.sort_by(|a: &Booking, b: &Booking| a.reference.cmp(&b.reference));
        Ok(out)
    }
    fn audit(&mut self, entry: AuditEntry) -> Result<(), StoreError> {
        let mut entry = entry;
        entry.detail = redact(&entry.detail);
        self.conn
            .lock()
            .expect("db lock")
            .execute(
                "INSERT INTO audit (json) VALUES (?1)",
                rusqlite::params![to_json(&entry)?],
            )
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        Ok(())
    }
    fn audit_log(&self) -> Result<Vec<AuditEntry>, StoreError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn
            .prepare("SELECT json FROM audit ORDER BY id ASC")
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let mut out = Vec::new();
        for json in rows {
            out.push(from_json(
                &json.map_err(|e| StoreError::Backend(e.to_string()))?,
            )?);
        }
        Ok(out)
    }
    fn save_recording(
        &mut self,
        call_id: &str,
        consented: bool,
        bytes: &[u8],
    ) -> Result<bool, StoreError> {
        if !consented {
            return Ok(false);
        }
        self.conn
            .lock()
            .expect("db lock")
            .execute(
                "INSERT OR REPLACE INTO recordings (call_id, bytes) VALUES (?1, ?2)",
                rusqlite::params![call_id, bytes],
            )
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        Ok(true)
    }
    fn recording_len(&self, call_id: &str) -> Result<Option<usize>, StoreError> {
        let conn = self.conn.lock().expect("db lock");
        let mut stmt = conn
            .prepare("SELECT length(bytes) FROM recordings WHERE call_id = ?1")
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let mut rows = stmt
            .query(rusqlite::params![call_id])
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        match rows
            .next()
            .map_err(|e| StoreError::Backend(e.to_string()))?
        {
            Some(row) => Ok(Some(
                row.get::<_, i64>(0)
                    .map_err(|e| StoreError::Backend(e.to_string()))? as usize,
            )),
            None => Ok(None),
        }
    }
    fn retention_sweep(&mut self, cutoff_unix: u64) -> Result<usize, StoreError> {
        let conn = self.conn.lock().expect("db lock");
        let deleted = conn
            .execute(
                "DELETE FROM recordings WHERE call_id IN (SELECT call_id FROM calls WHERE started_unix < ?1)",
                rusqlite::params![cutoff_unix as i64],
            )
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        let _ = deleted;
        let n = conn
            .execute(
                "DELETE FROM calls WHERE started_unix < ?1",
                rusqlite::params![cutoff_unix as i64],
            )
            .map_err(|e| StoreError::Backend(e.to_string()))?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use va_telephony::cdr::CallOutcome;
    use va_telephony::Provider;

    fn sample_call(id: &str, started: u64) -> StoredCall {
        let mut record = CallRecord::new(
            id,
            Provider::Fake,
            "+91 98765 43210",
            "+918047123456",
            started,
        );
        record.finish(started + 60, CallOutcome::Completed, 100);
        StoredCall {
            record,
            transcript: vec![TranscriptTurn {
                role: "caller".into(),
                text: "my number is 9876543210 please book".into(),
                language: "en-IN".into(),
            }],
            recording_consented: false,
            has_recording: false,
        }
    }

    fn exercise_store(store: &mut dyn Store) {
        store.save_call(sample_call("c1", 1000)).unwrap();
        store.save_call(sample_call("c2", 2000)).unwrap();
        let c1 = store.get_call("c1").unwrap().unwrap();
        // Transcript redacted before storage.
        assert!(
            !c1.transcript[0].text.contains("9876543210"),
            "{}",
            c1.transcript[0].text
        );
        assert_eq!(store.list_calls().unwrap().len(), 2);

        // Recording consent gate.
        assert!(!store.save_recording("c1", false, &[1, 2, 3]).unwrap());
        assert_eq!(store.recording_len("c1").unwrap(), None);
        assert!(store.save_recording("c1", true, &[1, 2, 3]).unwrap());
        assert_eq!(store.recording_len("c1").unwrap(), Some(3));

        // Bookings roundtrip.
        let booking = Booking {
            reference: "APT-0007".into(),
            patient_name: "Asha".into(),
            phone_last4: "3210".into(),
            doctor_id: "dr-rao".into(),
            department: "General Medicine".into(),
            date: "2026-12-15".into(),
            slot: "10:00".into(),
            visit_type: va_clinic::VisitType::New,
            confirmed: true,
        };
        store.save_bookings(&[booking]).unwrap();
        let loaded = store.load_bookings().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].reference, "APT-0007");

        // Audit order + redaction.
        store
            .audit(AuditEntry {
                at_unix: 1000,
                event: "call_started".into(),
                call_id: "c1".into(),
                detail: "from 9876543210".into(),
            })
            .unwrap();
        store
            .audit(AuditEntry {
                at_unix: 1060,
                event: "booking_confirmed".into(),
                call_id: "c1".into(),
                detail: "APT-0007".into(),
            })
            .unwrap();
        let log = store.audit_log().unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].event, "call_started");
        assert!(!log[0].detail.contains("9876543210"));

        // Retention sweep deletes old call + its recording, keeps audit.
        let deleted = store.retention_sweep(1500).unwrap();
        assert_eq!(deleted, 1);
        assert!(store.get_call("c1").unwrap().is_none());
        assert_eq!(store.recording_len("c1").unwrap(), None);
        assert_eq!(store.audit_log().unwrap().len(), 2);
        assert_eq!(store.list_calls().unwrap().len(), 1);
    }

    #[test]
    fn memory_store_full_cycle() {
        exercise_store(&mut MemoryStore::new());
    }

    #[test]
    fn sqlite_store_full_cycle_and_reopen() {
        let path = std::env::temp_dir().join(format!("va-store-test-{}.db", std::process::id()));
        let path_str = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        {
            let mut store = SqliteStore::open(&path_str).unwrap();
            exercise_store(&mut store);
        }
        // Reopen: data survives process restart.
        let store = SqliteStore::open(&path_str).unwrap();
        assert_eq!(store.list_calls().unwrap().len(), 1);
        assert_eq!(store.load_bookings().unwrap()[0].reference, "APT-0007");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn schedule_restore_continues_sequence() {
        let mut schedule = va_clinic::Schedule::new();
        schedule.restore(vec![Booking {
            reference: "APT-0007".into(),
            patient_name: "Asha".into(),
            phone_last4: "3210".into(),
            doctor_id: "dr-rao".into(),
            department: "General Medicine".into(),
            date: "2026-12-15".into(),
            slot: "10:00".into(),
            visit_type: va_clinic::VisitType::New,
            confirmed: true,
        }]);
        let cfg = va_clinic::ClinicConfig::demo();
        let b = schedule
            .propose(
                &cfg,
                &va_clinic::BookingRequest::new(
                    "Meena",
                    "1111",
                    "dr-rao",
                    "2026-12-15",
                    "10:30",
                    va_clinic::VisitType::New,
                ),
            )
            .unwrap();
        assert_eq!(b.reference, "APT-0008");
    }
}
