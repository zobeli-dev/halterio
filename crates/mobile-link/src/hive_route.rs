//! Which computer a phone sends a write of a bug's row to (H11's
//! `setHivePaused`), shared by both phone apps.
//!
//! A computer that relays the bug's session (its chat names another
//! device) keeps the account's `hive:` row, and its engine tells the bug's
//! own host first (docs/design/hive.md §2). The bug's host itself only
//! when nothing else lists the session: its row is then the only one the
//! phone reaches. Reads and messages (`HiveFiles`, `QueueMessage`, the
//! timers) keep going to the session's own host.

/// One connection that lists the bug's session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HiveHolder {
    /// The computer the phone reaches (its device id).
    pub host: String,
    /// The device the session runs on, as this computer's chat row names
    /// it; `None` or empty when the row doesn't say (an older host).
    pub chat_device: Option<String>,
    /// The phone reaches this computer now.
    pub online: bool,
}

/// The holder a row switch goes to: one that relays the session, a
/// reachable one first; else the session's own host; else any. `None`
/// when nothing lists it.
#[uniffi::export]
pub fn hive_row_holder(holders: Vec<HiveHolder>) -> Option<String> {
    let relays: Vec<&HiveHolder> = holders
        .iter()
        .filter(|holder| {
            holder
                .chat_device
                .as_deref()
                .is_some_and(|device| !device.is_empty() && device != holder.host)
        })
        .collect();
    if let Some(relay) = relays
        .iter()
        .find(|holder| holder.online)
        .or(relays.first())
    {
        return Some(relay.host.clone());
    }
    holders
        .iter()
        .find(|holder| holder.chat_device.as_deref() == Some(holder.host.as_str()))
        .or(holders.first())
        .map(|holder| holder.host.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holder(host: &str, device: Option<&str>, online: bool) -> HiveHolder {
        HiveHolder {
            host: host.into(),
            chat_device: device.map(str::to_owned),
            online,
        }
    }

    #[test]
    fn a_row_switch_goes_to_the_computer_that_keeps_the_accounts_row() {
        // A Cloud computer the phone reaches itself, and the Mac that relays it.
        assert_eq!(
            hive_row_holder(vec![
                holder("cloud-1", Some("cloud-1"), true),
                holder("studio", Some("cloud-1"), true),
            ]),
            Some("studio".into())
        );
        // A reachable relay before one that is offline.
        assert_eq!(
            hive_row_holder(vec![
                holder("air", Some("cloud-1"), false),
                holder("cloud-1", Some("cloud-1"), true),
                holder("studio", Some("cloud-1"), true),
            ]),
            Some("studio".into())
        );
        // Only an offline relay: still the relay, whose engine keeps the row.
        assert_eq!(
            hive_row_holder(vec![
                holder("air", Some("cloud-1"), false),
                holder("cloud-1", Some("cloud-1"), true),
            ]),
            Some("air".into())
        );
        // Only the host lists it (a Direct Link computer outside the account).
        assert_eq!(
            hive_row_holder(vec![holder("box", Some("box"), true)]),
            Some("box".into())
        );
        // A chat without its device (an older host) isn't taken for a relay.
        assert_eq!(
            hive_row_holder(vec![
                holder("old", Some(""), true),
                holder("box", Some("box"), true)
            ]),
            Some("box".into())
        );
        assert_eq!(
            hive_row_holder(vec![
                holder("old", None, true),
                holder("box", Some("box"), true)
            ]),
            Some("box".into())
        );
        // Nobody says where it runs: the first.
        assert_eq!(
            hive_row_holder(vec![holder("old", None, false)]),
            Some("old".into())
        );
        assert_eq!(hive_row_holder(Vec::new()), None);
    }
}
