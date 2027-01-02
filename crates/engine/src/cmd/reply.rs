//! Bounded replies for read-only commands: a large drawing must not turn one question into
//! megabytes that cut an agent's connection.

use serde_json::{Map, Value, json};

/// Most bytes of items (compact JSON) one reply carries; the rest is asked for with `offset`.
pub(crate) const MAX_REPLY_BYTES: usize = 64 * 1024;

/// `offset` and `limit` of `p` (`limit` defaults to `default`).
pub(crate) fn page_of(p: &Value, default: usize) -> (usize, usize) {
    let number = |k: &str| p.get(k).and_then(Value::as_u64).map(|n| usize::try_from(n).unwrap_or(usize::MAX));
    (number("offset").unwrap_or(0), number("limit").unwrap_or(default))
}

/// Up to `limit` values of `items` while they fit in [`MAX_REPLY_BYTES`], always at least one:
/// a first item too large on its own loses the fields in `bulky`, which are named in `omitted`.
pub(crate) fn fill(items: impl Iterator<Item = Value>, limit: usize, bulky: &[&str]) -> Vec<Value> {
    let mut used = 0usize;
    let mut out = Vec::new();
    for mut v in items.take(limit) {
        let mut len = v.to_string().len();
        if len > MAX_REPLY_BYTES
            && let Some(o) = v.as_object_mut()
        {
            let gone: Vec<&str> = bulky.iter().copied().filter(|k| o.remove(*k).is_some()).collect();
            o.insert("omitted".into(), json!({"fields": gone, "bytes": len, "reason": "larger than one reply"}));
            len = v.to_string().len();
        }
        used = used.saturating_add(len);
        if used > MAX_REPLY_BYTES && !out.is_empty() {
            break;
        }
        out.push(v);
    }
    out
}

/// Put `page` in `out` under `key`, with `returned`, and `nextOffset` while `total` has more.
pub(crate) fn insert_page(out: &mut Map<String, Value>, key: &str, page: Vec<Value>, offset: usize, total: usize) {
    let next = offset.saturating_add(page.len());
    out.insert("returned".into(), json!(page.len()));
    if next < total && !page.is_empty() {
        out.insert("truncated".into(), json!(true));
        out.insert("nextOffset".into(), json!(next));
    }
    out.insert(key.into(), Value::Array(page));
}
