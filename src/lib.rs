//! plato-tile-current — CurrentLayer adapter for tile export, import, transport
//!
//! Moves tiles between ships through the fleet current. Handles serialization,
//! chunking for large exports, and import validation.
//! Matches plato-ship-protocol::CurrentLayer trait.
//!
//! Sprint 3 Task S3-3: tile transport across the fleet.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

// ── Current Trait ─────────────────────────────────────────

/// Current layer: export/import/transport for tiles.
/// Matches plato-ship-protocol::CurrentLayer exactly.
pub trait CurrentLayer {
    fn export(&self, tile_ids: &[&str]) -> Vec<u8>;
    fn import(&mut self, data: &[u8]) -> ImportResult;
    fn transport_capacity(&self) -> usize;
}

// ── Tile Representation ───────────────────────────────────

#[derive(Debug, Clone)]
pub struct TransportTile {
    pub id: String,
    pub content: String,
    pub source: String,
    pub weight: f32,
    pub tier: DeployTier,
    pub created_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployTier {
    Live = 0,
    Monitored = 1,
    HumanGated = 2,
}

impl DeployTier {
    pub fn from_byte(b: u8) -> Self {
        match b {
            0 => DeployTier::Live,
            1 => DeployTier::Monitored,
            _ => DeployTier::HumanGated,
        }
    }
    pub fn to_byte(self) -> u8 {
        self as u8
    }
    pub fn name(self) -> &'static str {
        match self {
            DeployTier::Live => "live",
            DeployTier::Monitored => "monitored",
            DeployTier::HumanGated => "human_gated",
        }
    }
}

// ── Import Result ─────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ImportResult {
    pub imported: Vec<TransportTile>,
    pub rejected: Vec<RejectedTile>,
    pub total_bytes: usize,
    pub chunks_processed: usize,
}

#[derive(Debug, Clone)]
pub struct RejectedTile {
    pub reason: String,
    pub raw_line: String,
}

// ── Current Adapter ───────────────────────────────────────

/// Handles tile export/import across the fleet current.
/// Hand-rolled line protocol (no serde, cargo 1.75 compatible).
#[derive(Debug)]
pub struct CurrentAdapter {
    tiles: HashMap<String, TransportTile>,
    max_transport: usize, // max bytes per export
    imported_count: u64,
    exported_count: AtomicU64,
    rejected_count: u64,
}

impl Clone for CurrentAdapter {
    fn clone(&self) -> Self {
        Self {
            tiles: self.tiles.clone(),
            max_transport: self.max_transport,
            imported_count: self.imported_count,
            exported_count: AtomicU64::new(self.exported_count.load(Ordering::Relaxed)),
            rejected_count: self.rejected_count,
        }
    }
}

impl CurrentAdapter {
    pub fn new() -> Self {
        Self {
            tiles: HashMap::new(),
            max_transport: 1024 * 1024, // 1MB default
            imported_count: 0,
            exported_count: AtomicU64::new(0),
            rejected_count: 0,
        }
    }

    pub fn with_max_transport(mut self, max: usize) -> Self {
        self.max_transport = max;
        self
    }

    /// Store a tile
    pub fn store(&mut self, tile: TransportTile) -> bool {
        self.tiles.insert(tile.id.clone(), tile).is_none()
    }

    /// Get a tile by ID
    pub fn get(&self, id: &str) -> Option<&TransportTile> {
        self.tiles.get(id)
    }

    /// Remove a tile
    pub fn remove(&mut self, id: &str) -> Option<TransportTile> {
        self.tiles.remove(id)
    }

    /// Tile count
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// Export tiles matching IDs, returns serialized payload.
    ///
    /// The payload is at most `transport_capacity` bytes. Ids that are unknown,
    /// or whose tile no longer fits, are listed in `missing_ids`.
    pub fn export_tiles(&self, ids: &[&str]) -> ExportResult {
        // Room for the longest header.
        let header_room = format!("{HEADER}{}|{}", ids.len(), ids.len()).len();
        let mut body = String::new();
        let mut exported = 0;
        let mut missing = Vec::new();

        for id in ids {
            let line = self.tiles.get(*id).map(|tile| {
                format!(
                    "\nTILE\t{}\t{}\t{}\t{}\t{}\t{}",
                    escape(&tile.id),
                    escape(&tile.content),
                    escape(&tile.source),
                    tile.weight,
                    tile.tier.to_byte(),
                    tile.created_at
                )
            });
            match line {
                Some(line) if header_room + body.len() + line.len() <= self.max_transport => {
                    body.push_str(&line);
                    exported += 1;
                }
                _ => missing.push(id.to_string()),
            }
        }
        self.exported_count
            .fetch_add(exported as u64, Ordering::Relaxed);

        ExportResult {
            payload: format!("{HEADER}{exported}|{exported}{body}").into_bytes(),
            tiles_exported: exported,
            missing_ids: missing,
        }
    }

    /// Import tiles from serialized payload.
    ///
    /// Bad lines, and tiles missing from what a header announces, are listed in
    /// `rejected`. A tile cannot replace a stored one with a stricter tier.
    pub fn import_tiles(&mut self, data: &[u8]) -> ImportResult {
        let text = match std::str::from_utf8(data) {
            Ok(t) => t,
            Err(_) => {
                return ImportResult {
                    imported: Vec::new(),
                    rejected: vec![RejectedTile {
                        reason: "invalid utf8".to_string(),
                        raw_line: String::new(),
                    }],
                    total_bytes: data.len(),
                    chunks_processed: 0,
                }
            }
        };

        let mut imported = Vec::new();
        let mut rejected = Vec::new();
        let mut chunks = 0;
        // Set by the header: whether fields are escaped, and lines still due.
        let mut escaped = false;
        let mut due: u64 = 0;
        let short = |due: u64| RejectedTile {
            reason: format!("payload is short of {due} announced tiles"),
            raw_line: String::new(),
        };

        for line in text.split('\n').filter(|l| !l.is_empty()) {
            let header = line
                .strip_prefix(HEADER)
                .map(|rest| (true, rest))
                .or_else(|| line.strip_prefix(OLD_HEADER).map(|rest| (false, rest)));
            if let Some((new_format, counts)) = header {
                if due > 0 {
                    rejected.push(short(due));
                }
                escaped = new_format;
                due = 0;
                match counts.split('|').next().and_then(|n| n.parse().ok()) {
                    Some(n) => due = n,
                    None => rejected.push(RejectedTile {
                        reason: "bad header".to_string(),
                        raw_line: line.to_string(),
                    }),
                }
                chunks += 1;
                continue;
            }
            due = due.saturating_sub(1);
            let parsed =
                parse_line(line, escaped).and_then(|tile| match self.tiles.get(&tile.id) {
                    Some(old) if tile.tier.to_byte() < old.tier.to_byte() => Err(format!(
                        "would move a {} tile to {}",
                        old.tier.name(),
                        tile.tier.name()
                    )),
                    _ => Ok(tile),
                });
            match parsed {
                Ok(tile) => {
                    self.tiles.insert(tile.id.clone(), tile.clone());
                    imported.push(tile);
                    self.imported_count += 1;
                }
                Err(reason) => rejected.push(RejectedTile {
                    reason,
                    raw_line: line.to_string(),
                }),
            }
        }
        if due > 0 {
            rejected.push(short(due));
        }
        self.rejected_count += rejected.len() as u64;

        ImportResult {
            imported,
            rejected,
            total_bytes: data.len(),
            chunks_processed: chunks,
        }
    }

    /// Export all tiles
    pub fn export_all(&self) -> ExportResult {
        let ids: Vec<&str> = self.tiles.keys().map(|s| s.as_str()).collect();
        self.export_tiles(&ids)
    }

    /// Stats
    pub fn stats(&self) -> CurrentStats {
        CurrentStats {
            tile_count: self.tiles.len(),
            imported_count: self.imported_count,
            exported_count: self.exported_count.load(Ordering::Relaxed),
            rejected_count: self.rejected_count,
            max_transport: self.max_transport,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportResult {
    pub payload: Vec<u8>,
    pub tiles_exported: usize,
    pub missing_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct CurrentStats {
    pub tile_count: usize,
    pub imported_count: u64,
    pub exported_count: u64,
    pub rejected_count: u64,
    pub max_transport: usize,
}

impl Default for CurrentAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CurrentLayer for CurrentAdapter {
    fn export(&self, tile_ids: &[&str]) -> Vec<u8> {
        let result = self.export_tiles(tile_ids);
        result.payload
    }

    fn import(&mut self, data: &[u8]) -> ImportResult {
        self.import_tiles(data)
    }

    fn transport_capacity(&self) -> usize {
        self.max_transport
    }
}

// ── Wire format ───────────────────────────────────────────
// Fields are separated by tabs. In the current format a backslash, tab, line
// feed or carriage return inside a field is written as \\ \t \n \r.

const HEADER: &str = "PLATO_CURRENT2|";
/// Payloads from 0.1: fields are not escaped.
const OLD_HEADER: &str = "PLATO_CURRENT|";

fn escape(field: &str) -> String {
    field
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(field: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next() {
            Some('\\') => '\\',
            Some('t') => '\t',
            Some('n') => '\n',
            Some('r') => '\r',
            _ => return Err("bad escape".to_string()),
        });
    }
    Ok(out)
}

fn parse_line(line: &str, escaped: bool) -> Result<TransportTile, String> {
    let parts: Vec<&str> = line.split('\t').collect();
    if parts[0] != "TILE" {
        return Err("missing TILE prefix".to_string());
    }
    if !(6..=7).contains(&parts.len()) {
        return Err(format!("expected 6 fields or 7, got {}", parts.len()));
    }
    let text = |i: usize| {
        if escaped {
            unescape(parts[i])
        } else {
            Ok(parts[i].to_string())
        }
    };
    let weight = parts[4]
        .parse::<f32>()
        .ok()
        .filter(|w| w.is_finite())
        .ok_or("weight is not a finite number")?;
    let tier = match parts[5] {
        "0" => DeployTier::Live,
        "1" => DeployTier::Monitored,
        "2" => DeployTier::HumanGated,
        _ => return Err("unknown tier".to_string()),
    };
    let created_at = match parts.get(6) {
        Some(s) => s.parse().map_err(|_| "bad creation time")?,
        None => 0,
    };
    let id = text(1)?;
    if id.is_empty() {
        return Err("empty tile id".to_string());
    }
    Ok(TransportTile {
        id,
        content: text(2)?,
        source: text(3)?,
        weight,
        tier,
        created_at,
    })
}

// ── Tests ────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tile(id: &str, content: &str) -> TransportTile {
        TransportTile {
            id: id.to_string(),
            content: content.to_string(),
            source: "test".to_string(),
            weight: 0.8,
            tier: DeployTier::Live,
            created_at: 12345,
        }
    }

    #[test]
    fn test_store_and_get() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("tile-1", "hello"));
        let tile = cur.get("tile-1").unwrap();
        assert_eq!(tile.content, "hello");
    }

    #[test]
    fn test_store_overwrite() {
        let mut cur = CurrentAdapter::new();
        assert!(cur.store(sample_tile("tile-1", "v1")));
        assert!(!cur.store(sample_tile("tile-1", "v2"))); // overwrite
        assert_eq!(cur.get("tile-1").unwrap().content, "v2");
    }

    #[test]
    fn test_remove() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("tile-1", "hello"));
        assert!(cur.remove("tile-1").is_some());
        assert!(cur.get("tile-1").is_none());
    }

    #[test]
    fn test_export_import_roundtrip() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("tile-1", "hello world"));
        cur.store(sample_tile("tile-2", "foo|bar"));

        let exported = cur.export_tiles(&["tile-1", "tile-2"]);
        assert_eq!(exported.tiles_exported, 2);

        let mut cur2 = CurrentAdapter::new();
        let result = cur2.import_tiles(&exported.payload);
        assert_eq!(result.imported.len(), 2);
        assert!(result.rejected.is_empty());
        assert_eq!(cur2.get("tile-1").unwrap().content, "hello world");
        assert_eq!(cur2.get("tile-2").unwrap().content, "foo|bar");
    }

    #[test]
    fn test_export_missing_ids() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("tile-1", "exists"));

        let result = cur.export_tiles(&["tile-1", "tile-999"]);
        assert_eq!(result.tiles_exported, 1);
        assert_eq!(result.missing_ids, vec!["tile-999"]);
    }

    #[test]
    fn test_import_empty() {
        let mut cur = CurrentAdapter::new();
        let result = cur.import_tiles(b"");
        assert!(result.imported.is_empty());
        assert!(result.rejected.is_empty());
    }

    #[test]
    fn test_import_invalid_utf8() {
        let mut cur = CurrentAdapter::new();
        let bad: Vec<u8> = vec![0xFF, 0xFE];
        let result = cur.import_tiles(&bad);
        assert!(result.imported.is_empty());
        assert_eq!(result.rejected.len(), 1);
    }

    #[test]
    fn test_import_missing_prefix() {
        let mut cur = CurrentAdapter::new();
        let result = cur.import_tiles(b"not_a_tile_line\nTILE\ta\tb\tc\t0.5\t0\t100");
        assert_eq!(result.rejected.len(), 1);
        assert_eq!(result.imported.len(), 1);
    }

    #[test]
    fn test_import_empty_id() {
        let mut cur = CurrentAdapter::new();
        let result = cur.import_tiles(b"TILE\t\tcontent\tsrc\t0.5\t0\t100");
        assert!(result.imported.is_empty());
        assert_eq!(result.rejected.len(), 1);
    }

    #[test]
    fn test_import_malformed_field_count() {
        let mut cur = CurrentAdapter::new();
        let result = cur.import_tiles(b"TILE\tonly_two_fields");
        assert_eq!(result.rejected.len(), 1);
        assert!(result.rejected[0].reason.contains("expected 6 fields"));
    }

    #[test]
    fn test_deploy_tier() {
        assert_eq!(DeployTier::from_byte(0), DeployTier::Live);
        assert_eq!(DeployTier::from_byte(1), DeployTier::Monitored);
        assert_eq!(DeployTier::from_byte(2), DeployTier::HumanGated);
        assert_eq!(DeployTier::from_byte(99), DeployTier::HumanGated);
        assert_eq!(DeployTier::Live.to_byte(), 0);
    }

    #[test]
    fn test_export_all() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("a", "1"));
        cur.store(sample_tile("b", "2"));
        cur.store(sample_tile("c", "3"));

        let result = cur.export_all();
        assert_eq!(result.tiles_exported, 3);
        assert!(result.missing_ids.is_empty());
    }

    #[test]
    fn test_tab_protocol() {
        let line = "TILE\tid\tcontent with | pipes\tsrc\t0.5\t0\t100";
        let parts: Vec<&str> = line.splitn(7, '\t').collect();
        assert_eq!(parts.len(), 7);
        assert_eq!(parts[2], "content with | pipes");
    }

    #[test]
    fn test_roundtrip_with_pipes() {
        let mut cur = CurrentAdapter::new();
        cur.store(TransportTile {
            id: "pipe-test".to_string(),
            content: "has|pipes\\and|backslashes".to_string(),
            source: "src|with|pipes".to_string(),
            weight: 0.9,
            tier: DeployTier::Monitored,
            created_at: 999,
        });

        let exported = cur.export_tiles(&["pipe-test"]);
        let mut cur2 = CurrentAdapter::new();
        let result = cur2.import_tiles(&exported.payload);
        assert_eq!(result.imported.len(), 1);
        let tile = &result.imported[0];
        assert_eq!(tile.content, "has|pipes\\and|backslashes");
        assert_eq!(tile.source, "src|with|pipes");
        assert_eq!(tile.tier, DeployTier::Monitored);
    }

    #[test]
    fn test_transport_capacity() {
        let cur = CurrentAdapter::new().with_max_transport(512);
        assert_eq!(cur.transport_capacity(), 512);
    }

    #[test]
    fn test_current_layer_trait() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("t1", "data"));

        let payload = cur.export(&["t1"]);
        assert!(!payload.is_empty());

        let mut cur2 = CurrentAdapter::new();
        let result = cur2.import(&payload);
        assert_eq!(result.imported.len(), 1);
    }

    #[test]
    fn test_stats() {
        let mut cur = CurrentAdapter::new();
        cur.store(sample_tile("a", "1"));
        cur.export_tiles(&["a"]);
        cur.import_tiles(b"TILE\tb\tcontent\tsrc\t0.5\t0\t100");

        let stats = cur.stats();
        assert_eq!(stats.tile_count, 2); // a + b
        assert!(stats.imported_count > 0);
    }
}
