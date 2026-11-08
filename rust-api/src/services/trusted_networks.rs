// Trusted networks: the private networks and host names an admin lets the server fetch from
// (TrustedNetworks). The SSRF guard keeps them in memory; every replica reloads them on change
// here and on a timer, so a change on one replica reaches the others within RELOAD_EVERY.

use std::time::Duration;

use ipnet::IpNet;
use serde::Serialize;
use tracing::warn;

use crate::database::DatabasePool;
use crate::error::AppResult;
use crate::services::people::sql::{execute, fetch_all, fetch_optional};
use crate::services::url_guard::{self, AddressKind, EntryError, TrustEntry};

const RELOAD_EVERY: Duration = Duration::from_secs(60);

/// One trusted entry, with what it covers spelled out for the settings page.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct TrustedNetwork {
    pub id: i32,
    pub value: String,
    pub label: Option<String>,
    /// "network", "host" or "host_suffix".
    pub kind: String,
    /// Networks: the kind of space, its first and last address and how many addresses
    /// (None when too many to count, i.e. IPv6 wider than /65).
    pub address_kind: Option<AddressKind>,
    pub first: Option<String>,
    pub last: Option<String>,
    pub prefix_len: Option<u8>,
    pub max_prefix_len: Option<u8>,
    pub address_count: Option<u64>,
}

fn describe(id: i32, label: Option<String>, entry: &TrustEntry) -> TrustedNetwork {
    let mut t = TrustedNetwork {
        id,
        value: entry.value(),
        label,
        kind: String::new(),
        address_kind: None,
        first: None,
        last: None,
        prefix_len: None,
        max_prefix_len: None,
        address_count: None,
    };
    match entry {
        TrustEntry::Network(n) => {
            let host_bits = (n.max_prefix_len() - n.prefix_len()) as u32;
            t.kind = "network".into();
            t.address_kind = Some(url_guard::address_kind(n.network()));
            t.first = Some(n.network().to_string());
            t.last = Some(n.broadcast().to_string());
            t.prefix_len = Some(n.prefix_len());
            t.max_prefix_len = Some(n.max_prefix_len());
            t.address_count = (host_bits < 64).then(|| 1u64 << host_bits);
        }
        TrustEntry::Host(_) => t.kind = "host".into(),
        TrustEntry::HostSuffix(_) => t.kind = "host_suffix".into(),
    }
    t
}

async fn rows(db: &DatabasePool) -> AppResult<Vec<(i32, String, Option<String>)>> {
    Ok(fetch_all!(
        db,
        r#"SELECT entryid AS entryid, pattern AS pattern, label AS label FROM "TrustedNetworks" ORDER BY entryid"#,
        [],
        |r| (r.int("entryid")? as i32, r.str("pattern")?, r.opt_str("label")?)
    ))
}

/// Every trusted entry, as the settings page shows them.
pub async fn list(db: &DatabasePool) -> AppResult<Vec<TrustedNetwork>> {
    Ok(rows(db)
        .await?
        .into_iter()
        .filter_map(|(id, value, label)| url_guard::parse_entry(&value).ok().map(|e| describe(id, label, &e)))
        .collect())
}

/// Load the entries into the guard.
pub async fn reload(db: &DatabasePool) -> AppResult<()> {
    let mut entries = Vec::new();
    for (_, value, _) in rows(db).await? {
        match url_guard::parse_entry(&value) {
            Ok(e) => entries.push(e),
            Err(e) => warn!("Ignoring trusted network entry {:?}: {:?}", value, e),
        }
    }
    url_guard::set_trusted(entries);
    Ok(())
}

/// Reload every RELOAD_EVERY, picking up changes made on other replicas.
pub fn spawn_reloader(db: DatabasePool) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(RELOAD_EVERY).await;
            if let Err(e) = reload(&db).await {
                warn!("Loading trusted networks failed: {}", e);
            }
        }
    });
}

/// Why adding an entry failed.
pub enum AddError {
    Invalid(EntryError),
    Exists,
    Db(crate::error::AppError),
}

impl From<crate::error::AppError> for AddError {
    fn from(e: crate::error::AppError) -> Self {
        AddError::Db(e)
    }
}

impl From<sqlx::Error> for AddError {
    fn from(e: sqlx::Error) -> Self {
        AddError::Db(e.into())
    }
}

/// Trust what the admin typed. Returns the stored entry.
pub async fn add(db: &DatabasePool, raw: &str, label: Option<&str>) -> Result<TrustedNetwork, AddError> {
    let entry = url_guard::parse_entry(raw).map_err(AddError::Invalid)?;
    let value = entry.value();
    let label = label.map(str::trim).filter(|l| !l.is_empty()).map(|l| l.chars().take(255).collect::<String>());
    let existing = fetch_optional!(db, r#"SELECT entryid AS entryid FROM "TrustedNetworks" WHERE pattern = $1"#, [&value], |r| r.int("entryid")?);
    if existing.is_some() {
        return Err(AddError::Exists);
    }
    execute!(db, r#"INSERT INTO "TrustedNetworks" (pattern, label) VALUES ($1, $2)"#, [&value, &label]);
    reload(db).await?;
    let id = fetch_optional!(db, r#"SELECT entryid AS entryid FROM "TrustedNetworks" WHERE pattern = $1"#, [&value], |r| r.int("entryid")? as i32)
        .unwrap_or_default();
    Ok(describe(id, label, &entry))
}

/// Stop trusting an entry. Returns whether it existed.
pub async fn remove(db: &DatabasePool, id: i32) -> AppResult<bool> {
    let n = execute!(db, r#"DELETE FROM "TrustedNetworks" WHERE entryid = $1"#, [id]);
    reload(db).await?;
    Ok(n > 0)
}

/// The entries the settings page offers for a refused address: the address alone, its whole
/// block, and the host name it was reached under.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Suggestion {
    /// "host", "address" or "block".
    pub kind: String,
    pub value: String,
}

pub fn suggestions(report: &url_guard::UrlReport) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    let mut push = |kind: &str, value: String| {
        if !out.iter().any(|s| s.value == value) {
            out.push(Suggestion { kind: kind.into(), value });
        }
    };
    let blocked: Vec<_> = report.addresses.iter().filter(|a| a.verdict == url_guard::Verdict::Blocked).collect();
    if blocked.is_empty() {
        return Vec::new();
    }
    if let Some(host) = report.host.as_deref().filter(|h| h.parse::<std::net::IpAddr>().is_err()) {
        push("host", host.to_string());
    }
    for a in &blocked {
        if let Ok(ip) = a.ip.parse::<std::net::IpAddr>() {
            push("address", IpNet::from(url_guard::effective_ip(ip)).to_string());
        }
    }
    for a in &blocked {
        if let Some(block) = &a.block {
            push("block", block.clone());
        }
    }
    out
}
