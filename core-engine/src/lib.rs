//! FairPay zero-dependency core escrow, negotiation, and verification engine.
//!
//! All monetary accounting uses integer minor units (`Money = u128`), deterministic
//! pure-Rust FIPS 180-4 SHA-256 commitments, and an explicit `SettlementAdapter`
//! boundary (`InMemoryLedgerAdapter` by default at $0 gas cost).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub mod dispute;
pub mod escrow;
pub mod negotiation;
pub mod verifier;

pub use dispute::DisputeConfig;
pub use escrow::{BucketStatus, EscrowVault, LedgerReceipt, MilestoneBucket, ReceiptAction};
pub use negotiation::{
    allocate_from_bps, MilestoneDraft, NegotiationSession, NegotiationStatus, OfferRevision,
    DEFAULT_REVIEW_WINDOW_SECS, MAX_REVIEW_WINDOW_SECS, MIN_REVIEW_WINDOW_SECS,
};
pub use verifier::{
    ArtifactVerifier, ConcurrentCoordinator, Sha256ArtifactVerifier, VerificationOutcome,
    VerificationReport, VerificationRequest,
};

/// Monetary amount in integer minor units (for example, cents or wei).
pub type Money = u128;

/// Unix timestamp in whole seconds.
pub type TimestampSecs = u64;

/// Identifier for a client, developer, or arbitrator.
pub type PartyId = String;

/// Identifier for an escrow project.
pub type ProjectId = String;

/// SHA-256 commitment digest over canonical negotiated terms.
pub type TermsHash = [u8; 32];

/// Basis-point denominator (100.00% = 10,000 bps).
pub const BPS_DENOMINATOR: u128 = 10_000;

/// Abstract clock source for deterministic time-based transitions.
pub trait Clock: Send + Sync {
    fn now(&self) -> TimestampSecs;
}

/// Deterministic, thread-safe, cloneable manual clock backed by `Arc<AtomicU64>`.
#[derive(Debug, Clone)]
pub struct ManualClock {
    now_secs: Arc<AtomicU64>,
}

impl ManualClock {
    pub fn new(initial_secs: TimestampSecs) -> Self {
        Self {
            now_secs: Arc::new(AtomicU64::new(initial_secs)),
        }
    }

    /// Advances the clock using saturating addition so `u64::MAX` boundaries never wrap.
    pub fn advance(&self, delta_secs: u64) {
        let _ = self
            .now_secs
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                Some(cur.saturating_add(delta_secs))
            });
    }

    pub fn set(&self, ts: TimestampSecs) {
        self.now_secs.store(ts, Ordering::SeqCst);
    }
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Clock for ManualClock {
    fn now(&self) -> TimestampSecs {
        self.now_secs.load(Ordering::SeqCst)
    }
}

/// How client funds are deposited into the project's `EscrowVault`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundingMode {
    FullUpfront,
    MilestoneGated,
}

/// How milestone deliverables are verified before release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationMethod {
    ClientApprovalWithTimeout,
    ArtifactHashMatch,
    RepoCommitCheck,
}

/// Unified domain error type for all FairPay core operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    InvalidInput(String),
    Unauthorized(String),
    WrongTurn {
        expected: PartyId,
        actual: PartyId,
    },
    InvalidState {
        expected: String,
        actual: String,
    },
    RoundLimitReached {
        max_rounds: u32,
    },
    OfferExpired,
    TermsHashMismatch,
    AllocationMismatch {
        expected: Money,
        actual: Money,
    },
    BpsTotalInvalid {
        actual: u32,
    },
    InsufficientFunding {
        required: Money,
        provided: Money,
    },
    UnfundedMilestone(usize),
    ImproperWithdrawalBlocked(String),
    DeadlineNotReached {
        deadline: TimestampSecs,
        now: TimestampSecs,
    },
    DeadlinePassed {
        deadline: TimestampSecs,
        now: TimestampSecs,
    },
    AlreadySettled(usize),
    DisputeAlreadyOpen(usize),
    VerificationFailed(String),
    ProjectNotFound(ProjectId),
    ConservationViolation(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::InvalidInput(msg) => write!(f, "invalid input: {msg}"),
            CoreError::Unauthorized(msg) => write!(f, "unauthorized: {msg}"),
            CoreError::WrongTurn { expected, actual } => {
                write!(f, "wrong turn: expected '{expected}', got '{actual}'")
            }
            CoreError::InvalidState { expected, actual } => {
                write!(f, "invalid state: expected {expected}, actual {actual}")
            }
            CoreError::RoundLimitReached { max_rounds } => {
                write!(
                    f,
                    "negotiation round limit reached (max_rounds = {max_rounds})"
                )
            }
            CoreError::OfferExpired => write!(f, "negotiation offer has expired"),
            CoreError::TermsHashMismatch => write!(f, "negotiated terms hash mismatch"),
            CoreError::AllocationMismatch { expected, actual } => {
                write!(
                    f,
                    "allocation mismatch: expected {expected}, actual {actual}"
                )
            }
            CoreError::BpsTotalInvalid { actual } => {
                write!(f, "basis-point splits must sum to 10000, got {actual}")
            }
            CoreError::InsufficientFunding { required, provided } => {
                write!(
                    f,
                    "insufficient funding: required {required}, provided {provided}"
                )
            }
            CoreError::UnfundedMilestone(idx) => {
                write!(
                    f,
                    "milestone {idx} is unfunded and cannot start or accept work"
                )
            }
            CoreError::ImproperWithdrawalBlocked(reason) => {
                write!(f, "improper withdrawal blocked: {reason}")
            }
            CoreError::DeadlineNotReached { deadline, now } => {
                write!(f, "deadline not reached: deadline={deadline}, now={now}")
            }
            CoreError::DeadlinePassed { deadline, now } => {
                write!(f, "deadline already passed: deadline={deadline}, now={now}")
            }
            CoreError::AlreadySettled(idx) => write!(f, "milestone {idx} is already settled"),
            CoreError::DisputeAlreadyOpen(idx) => {
                write!(f, "milestone {idx} already has an open dispute")
            }
            CoreError::VerificationFailed(msg) => write!(f, "verification failed: {msg}"),
            CoreError::ProjectNotFound(pid) => write!(f, "project not found: {pid}"),
            CoreError::ConservationViolation(msg) => {
                write!(f, "escrow conservation violation: {msg}")
            }
        }
    }
}

impl Error for CoreError {}

/// Settlement boundary allowing zero-cost local ledger execution or optional batched anchoring.
pub trait SettlementAdapter: Send + Sync {
    fn record_deposit(
        &self,
        project_id: &str,
        from: &str,
        amount: Money,
    ) -> Result<String, CoreError>;

    fn record_payout(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError>;

    fn record_refund(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError>;
}

/// Kind of settlement movement recorded by `InMemoryLedgerAdapter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettlementKind {
    Deposit,
    Payout,
    Refund,
}

/// Immutable settlement entry recorded by `InMemoryLedgerAdapter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettlementRecord {
    pub seq: u64,
    pub tx_ref: String,
    pub project_id: ProjectId,
    pub kind: SettlementKind,
    pub party_id: PartyId,
    pub amount: Money,
    pub reason: String,
}

#[derive(Debug, Default)]
struct LedgerState {
    next_seq: u64,
    by_project: BTreeMap<ProjectId, Vec<SettlementRecord>>,
}

/// Thread-safe, zero-gas in-memory ledger adapter for local execution and testing.
#[derive(Debug, Clone, Default)]
pub struct InMemoryLedgerAdapter {
    state: Arc<Mutex<LedgerState>>,
}

impl InMemoryLedgerAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    fn record(
        &self,
        project_id: &str,
        kind: SettlementKind,
        party_id: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        if project_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "project_id must not be empty".to_string(),
            ));
        }
        if party_id.trim().is_empty() {
            return Err(CoreError::InvalidInput(
                "party_id must not be empty".to_string(),
            ));
        }
        if amount == 0 {
            return Err(CoreError::InvalidInput(
                "settlement amount must be > 0".to_string(),
            ));
        }

        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.next_seq = guard.next_seq.saturating_add(1);
        let seq = guard.next_seq;
        let tag = match kind {
            SettlementKind::Deposit => "dep",
            SettlementKind::Payout => "pay",
            SettlementKind::Refund => "ref",
        };
        let tx_ref = format!("inmem:{project_id}:{tag}:{seq}");
        let rec = SettlementRecord {
            seq,
            tx_ref: tx_ref.clone(),
            project_id: project_id.to_string(),
            kind,
            party_id: party_id.to_string(),
            amount,
            reason: reason.to_string(),
        };
        guard
            .by_project
            .entry(project_id.to_string())
            .or_default()
            .push(rec);
        Ok(tx_ref)
    }

    pub fn records_for_project(&self, project_id: &str) -> Vec<SettlementRecord> {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .by_project
            .get(project_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn total_records(&self) -> usize {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.by_project.values().map(Vec::len).sum()
    }

    /// Returns `(deposited, paid_out, refunded)` totals for a given project.
    pub fn project_totals(&self, project_id: &str) -> (Money, Money, Money) {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut deposited: Money = 0;
        let mut paid_out: Money = 0;
        let mut refunded: Money = 0;
        if let Some(records) = guard.by_project.get(project_id) {
            for r in records {
                match r.kind {
                    SettlementKind::Deposit => deposited = deposited.saturating_add(r.amount),
                    SettlementKind::Payout => paid_out = paid_out.saturating_add(r.amount),
                    SettlementKind::Refund => refunded = refunded.saturating_add(r.amount),
                }
            }
        }
        (deposited, paid_out, refunded)
    }

    /// Returns total gas fees paid (`0` for the off-chain in-memory ledger).
    pub fn gas_cost_paid(&self) -> Money {
        0
    }
}

impl SettlementAdapter for InMemoryLedgerAdapter {
    fn record_deposit(
        &self,
        project_id: &str,
        from: &str,
        amount: Money,
    ) -> Result<String, CoreError> {
        self.record(project_id, SettlementKind::Deposit, from, amount, "deposit")
    }

    fn record_payout(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        self.record(project_id, SettlementKind::Payout, to, amount, reason)
    }

    fn record_refund(
        &self,
        project_id: &str,
        to: &str,
        amount: Money,
        reason: &str,
    ) -> Result<String, CoreError> {
        self.record(project_id, SettlementKind::Refund, to, amount, reason)
    }
}

pub(crate) fn checked_add_money(a: Money, b: Money, ctx: &str) -> Result<Money, CoreError> {
    a.checked_add(b)
        .ok_or_else(|| CoreError::ConservationViolation(format!("u128 overflow in {ctx}")))
}

/// Pure-Rust FIPS 180-4 SHA-256 implementation shared across FairPay modules.
pub(crate) mod sha256 {
    const H_INIT: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    #[allow(dead_code)]
    pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
        let mut hasher = Sha256Hasher::new();
        hasher.update(data);
        hasher.finalize()
    }

    #[derive(Debug, Clone)]
    pub(crate) struct Sha256Hasher {
        state: [u32; 8],
        buffer: [u8; 64],
        buf_len: usize,
        total_bytes: u128,
    }

    impl Sha256Hasher {
        pub(crate) fn new() -> Self {
            Self {
                state: H_INIT,
                buffer: [0u8; 64],
                buf_len: 0,
                total_bytes: 0,
            }
        }

        pub(crate) fn update(&mut self, mut data: &[u8]) {
            if data.is_empty() {
                return;
            }
            self.total_bytes = self.total_bytes.saturating_add(data.len() as u128);

            if self.buf_len > 0 {
                let take = (64 - self.buf_len).min(data.len());
                self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
                self.buf_len += take;
                data = &data[take..];
                if self.buf_len == 64 {
                    compress(&mut self.state, &self.buffer);
                    self.buf_len = 0;
                }
            }

            while data.len() >= 64 {
                compress(&mut self.state, &data[..64]);
                data = &data[64..];
            }

            if !data.is_empty() {
                self.buffer[..data.len()].copy_from_slice(data);
                self.buf_len = data.len();
            }
        }

        #[allow(dead_code)]
        pub(crate) fn update_u32(&mut self, v: u32) {
            self.update(&v.to_be_bytes());
        }

        pub(crate) fn update_u64(&mut self, v: u64) {
            self.update(&v.to_be_bytes());
        }

        pub(crate) fn update_u128(&mut self, v: u128) {
            self.update(&v.to_be_bytes());
        }

        pub(crate) fn update_str(&mut self, s: &str) {
            self.update_u64(s.len() as u64);
            self.update(s.as_bytes());
        }

        pub(crate) fn finalize(mut self) -> [u8; 32] {
            let bit_len = self.total_bytes.wrapping_mul(8) as u64;

            self.buffer[self.buf_len] = 0x80;
            self.buf_len += 1;

            if self.buf_len > 56 {
                self.buffer[self.buf_len..64].fill(0);
                compress(&mut self.state, &self.buffer);
                self.buf_len = 0;
            }

            self.buffer[self.buf_len..56].fill(0);
            self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
            compress(&mut self.state, &self.buffer);

            let mut out = [0u8; 32];
            for (chunk, word) in out.chunks_exact_mut(4).zip(self.state.iter()) {
                chunk.copy_from_slice(&word.to_be_bytes());
            }
            out
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    #[cfg(test)]
    mod tests {
        use super::{sha256, Sha256Hasher};

        fn to_hex(bytes: &[u8; 32]) -> String {
            let mut s = String::with_capacity(64);
            for b in bytes {
                s.push_str(&format!("{b:02x}"));
            }
            s
        }

        #[test]
        fn nist_vectors_and_boundaries() {
            assert_eq!(
                to_hex(&sha256(b"")),
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            );
            assert_eq!(
                to_hex(&sha256(b"abc")),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            );
            assert_eq!(
                to_hex(&sha256(
                    b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
                )),
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
            );
            assert_eq!(
                to_hex(&sha256(&[b'a'; 55])),
                "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318"
            );
            assert_eq!(
                to_hex(&sha256(&[b'a'; 56])),
                "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a"
            );
            assert_eq!(
                to_hex(&sha256(&[b'a'; 64])),
                "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
            );
            assert_eq!(
                to_hex(&sha256(&vec![b'a'; 1_000_000])),
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
            );
        }

        #[test]
        fn chunked_update_matches_oneshot() {
            let payload =
                b"fairpay-deterministic-sha256-chunked-stream-verification-0123456789abcdef";
            let expected = sha256(payload);

            let mut h1 = Sha256Hasher::new();
            for byte in payload.chunks(1) {
                h1.update(byte);
            }
            assert_eq!(h1.finalize(), expected);

            let mut h7 = Sha256Hasher::new();
            for chunk in payload.chunks(7) {
                h7.update(chunk);
            }
            assert_eq!(h7.finalize(), expected);
        }

        #[test]
        fn length_prefixed_str_prevents_concatenation_collision() {
            let mut h_ab_c = Sha256Hasher::new();
            h_ab_c.update_str("ab");
            h_ab_c.update_str("c");

            let mut h_a_bc = Sha256Hasher::new();
            h_a_bc.update_str("a");
            h_a_bc.update_str("bc");

            assert_ne!(h_ab_c.finalize(), h_a_bc.finalize());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Clock, CoreError, InMemoryLedgerAdapter, ManualClock, SettlementAdapter, SettlementKind,
    };

    #[test]
    fn manual_clock_clone_shares_state_and_saturates() {
        let clock = ManualClock::new(100);
        let cloned = clock.clone();
        assert_eq!(clock.now(), 100);
        assert_eq!(cloned.now(), 100);

        clock.advance(60);
        assert_eq!(cloned.now(), 160);

        cloned.set(u64::MAX - 5);
        clock.advance(100);
        assert_eq!(clock.now(), u64::MAX);
    }

    #[test]
    fn in_memory_adapter_validates_and_tracks_zero_gas() {
        let adapter = InMemoryLedgerAdapter::new();
        assert_eq!(adapter.gas_cost_paid(), 0);

        assert!(matches!(
            adapter.record_deposit("", "alice", 100),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(matches!(
            adapter.record_deposit("p1", "   ", 100),
            Err(CoreError::InvalidInput(_))
        ));
        assert!(matches!(
            adapter.record_deposit("p1", "alice", 0),
            Err(CoreError::InvalidInput(_))
        ));

        let tx1 = adapter.record_deposit("p1", "client", 1_000).unwrap();
        let tx2 = adapter
            .record_payout("p1", "dev", 600, "milestone_0")
            .unwrap();
        let tx3 = adapter
            .record_refund("p1", "client", 400, "cancel")
            .unwrap();

        assert_eq!(tx1, "inmem:p1:dep:1");
        assert_eq!(tx2, "inmem:p1:pay:2");
        assert_eq!(tx3, "inmem:p1:ref:3");
        assert_eq!(adapter.total_records(), 3);
        assert_eq!(adapter.project_totals("p1"), (1_000, 600, 400));
        let recs = adapter.records_for_project("p1");
        assert_eq!(recs[0].kind, SettlementKind::Deposit);
        assert_eq!(recs[1].kind, SettlementKind::Payout);
        assert_eq!(recs[2].kind, SettlementKind::Refund);
        assert_eq!(adapter.gas_cost_paid(), 0);
    }
}
