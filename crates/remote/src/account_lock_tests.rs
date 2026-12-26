use serde_json::json;

use super::*;
use crate::identity::{Identity, hex};

const USER: &str = "user_01JVECTOR";

fn seed(label: &str) -> [u8; 32] {
    blake2s(&[b"halterio-test-vector\0", label.as_bytes()])
}

/// A device with fixed keys: its entry (unapproved) and its signing key.
struct Dev {
    entry: ChainEntry,
    key: SigningKey,
}

fn dev(id: &str, kind: &str) -> Dev {
    let noise = Identity::from_private(seed(&format!("{id} static")));
    let key = SigningKey::from_seed(seed(&format!("{id} signing")));
    Dev {
        entry: ChainEntry {
            device_id: id.into(),
            kind: kind.into(),
            public_key: b64(noise.public_key()),
            signing_key: (kind != "cloud").then(|| b64(&key.public_key())),
            admission: 1,
            approved_by: None,
            revoked: false,
        },
        key,
    }
}

fn approve(by: &Dev, generation: u64, target: &mut Dev) {
    target.entry.approved_by = Some(sign_approval(
        &by.key,
        USER,
        generation,
        &by.entry.device_id,
        &target.entry.subject(),
    ));
}

fn self_approve(d: &mut Dev, generation: u64) {
    d.entry.approved_by = Some(sign_approval(
        &d.key,
        USER,
        generation,
        &d.entry.device_id.clone(),
        &d.entry.subject(),
    ));
}

fn lock(by: &Dev, generation: u64, seq: u64, recovery: Option<&RecoveryCode>) -> LockRecord {
    LockRecord::signed(
        USER,
        true,
        generation,
        seq,
        &by.entry.device_id,
        recovery.map(RecoveryCode::public_key),
        &by.entry.device_id,
        &by.key,
    )
}

fn ids(set: &BTreeSet<String>) -> Vec<&str> {
    set.iter().map(String::as_str).collect()
}

#[test]
fn messages_are_one_field_per_line_under_a_domain() {
    let s = Subject {
        device_id: "phone-1",
        kind: "phone",
        public_key: "PK",
        signing_key: Some("SK"),
        admission: 0,
    };
    assert_eq!(
        approval_message("u", 3, "mac-1", &s),
        "halterio-account-approve-v1\nu\n3\nmac-1\nphone-1\nphone\nPK\nSK\n1"
    );
    let cloud = Subject {
        signing_key: None,
        admission: 2,
        ..s
    };
    assert_eq!(
        approval_message("u", 3, "mac-1", &cloud),
        "halterio-account-approve-v1\nu\n3\nmac-1\nphone-1\nphone\nPK\n\n2"
    );
    assert_eq!(
        revocation_message("u", "phone-1", 1, "phone-1"),
        "halterio-account-revoke-v1\nu\nphone-1\n1\nphone-1"
    );
}

#[test]
fn a_chain_approves_from_its_root_only() {
    let mut mac = dev("mac", "computer");
    let mut phone = dev("phone", "phone");
    let mut intruder = dev("intruder", "computer");
    self_approve(&mut mac, 1);
    approve(&mac, 1, &mut phone);
    // Self-approved, but not the root.
    self_approve(&mut intruder, 1);
    let record = lock(&mac, 1, 1, None);
    let entries = vec![
        mac.entry.clone(),
        phone.entry.clone(),
        intruder.entry.clone(),
    ];
    assert_eq!(
        ids(&approved_ids(USER, &record, &entries)),
        ["mac", "phone"]
    );

    // A forged root: the edge names the intruder root without its signature.
    let mut forged = record.clone();
    forged.root_device_id = "intruder".into();
    assert!(!forged.signed_by(USER, mac.entry.signing_key.as_deref().unwrap()));

    // An approval for other keys (the edge swapped the phone's key) fails.
    let mut swapped = phone.entry.clone();
    swapped.public_key = dev("other", "phone").entry.public_key;
    let entries = vec![mac.entry.clone(), swapped];
    assert_eq!(ids(&approved_ids(USER, &record, &entries)), ["mac"]);

    // Off: nothing is approved by the lock (the directory introduces).
    let mut off = record.clone();
    off.enabled = false;
    assert!(approved_ids(USER, &off, &[mac.entry.clone()]).is_empty());
}

#[test]
fn approvals_by_revoked_devices_and_older_generations_dont_count() {
    let mut mac = dev("mac", "computer");
    let mut old = dev("old", "phone");
    let mut child = dev("child", "computer");
    let mut stale = dev("stale", "computer");
    self_approve(&mut mac, 2);
    approve(&mac, 2, &mut old);
    approve(&old, 2, &mut child);
    approve(&mac, 1, &mut stale);
    let record = lock(&mac, 2, 5, None);
    let mut entries = vec![
        mac.entry.clone(),
        old.entry.clone(),
        child.entry.clone(),
        stale.entry.clone(),
    ];
    assert_eq!(
        ids(&approved_ids(USER, &record, &entries)),
        ["child", "mac", "old"]
    );
    entries[1].revoked = true;
    assert_eq!(ids(&approved_ids(USER, &record, &entries)), ["mac"]);
}

#[test]
fn the_recovery_key_approves_a_device_itself() {
    let mut mac = dev("mac", "computer");
    let mut laptop = dev("laptop", "computer");
    self_approve(&mut mac, 1);
    let code = RecoveryCode::from_bytes(&[7; 15]);
    let record = lock(&mac, 1, 1, Some(&code));
    laptop.entry.approved_by = Some(sign_approval(
        &code.signing_key(),
        USER,
        1,
        RECOVERY_APPROVER,
        &laptop.entry.subject(),
    ));
    let entries = vec![mac.entry.clone(), laptop.entry.clone()];
    assert_eq!(
        ids(&approved_ids(USER, &record, &entries)),
        ["laptop", "mac"]
    );
    // A wrong code's key doesn't.
    let wrong = RecoveryCode::from_bytes(&[8; 15]);
    let mut entries = entries;
    entries[1].approved_by = Some(sign_approval(
        &wrong.signing_key(),
        USER,
        1,
        RECOVERY_APPROVER,
        &laptop.entry.subject(),
    ));
    assert_eq!(ids(&approved_ids(USER, &record, &entries)), ["mac"]);
}

#[test]
fn recovery_codes_parse_loosely_and_never_print() {
    let code = RecoveryCode::from_bytes(&[0xa5; 15]);
    let shown = code.display();
    assert_eq!(shown.len(), 24 + 5);
    assert_eq!(RecoveryCode::parse(&shown), Some(code.clone()));
    assert_eq!(
        RecoveryCode::parse(&shown.to_lowercase().replace('-', " ")),
        Some(code.clone())
    );
    // Pasted on Windows, or from a note that typeset the dashes.
    let pasted = format!(
        " {}\r\n",
        shown
            .replace('-', "\u{2013}")
            .replacen('\u{2013}', "\u{a0}", 1)
    );
    assert_eq!(RecoveryCode::parse(&pasted), Some(code.clone()));
    assert_eq!(RecoveryCode::parse("0O1IL"), None);
    let typed = "0".repeat(20) + "OIL1";
    assert_eq!(
        RecoveryCode::parse(&typed).unwrap().display(),
        "0000-0000-0000-0000-0000-0111"
    );
    assert_eq!(RecoveryCode::parse("U").map(|c| c.display()), None);
    assert!(!format!("{code:?}").contains(&shown[..4]));
    let fresh = RecoveryCode::generate().unwrap();
    assert_ne!(fresh, RecoveryCode::generate().unwrap());
}

#[test]
fn join_codes_are_four_groups_of_digits_and_cover_both_keys() {
    let phone = dev("phone", "phone").entry;
    let code = phone.join_code();
    assert_eq!(code.len(), 19);
    assert!(
        code.split('-')
            .all(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_digit()))
    );
    let mut other = phone.clone();
    other.signing_key = dev("other", "phone").entry.signing_key;
    assert_ne!(other.join_code(), code);
    other = phone.clone();
    other.public_key = dev("other", "phone").entry.public_key;
    assert_ne!(other.join_code(), code);
}

#[test]
fn a_host_pins_the_lock_and_ignores_a_forged_lock_off() {
    let mut mac = dev("mac", "computer");
    let mut phone = dev("phone", "phone");
    let mut intruder = dev("intruder", "computer");
    self_approve(&mut mac, 1);
    approve(&mac, 1, &mut phone);
    let on = lock(&mac, 1, 1, None);
    let entries = vec![
        mac.entry.clone(),
        phone.entry.clone(),
        intruder.entry.clone(),
    ];

    let mut pin = LockPin::default();
    let applied = pin.apply(USER, Some(&on), &entries);
    assert!(applied.changed);
    assert_eq!(ids(applied.approved.as_ref().unwrap()), ["mac", "phone"]);

    // The edge drops the record: still locked.
    let applied = pin.apply(USER, None, &entries);
    assert_eq!(ids(applied.approved.as_ref().unwrap()), ["mac", "phone"]);

    // A "lock off" signed by a device the host never trusted is refused.
    let off = LockRecord::signed(USER, false, 1, 2, "mac", None, "intruder", &intruder.key);
    let applied = pin.apply(USER, Some(&off), &entries);
    assert_eq!(applied.refused, Some(Refusal::Untrusted));
    assert!(pin.locked());

    // One without a valid signature is too.
    let mut unsigned = LockRecord::signed(USER, false, 1, 2, "mac", None, "mac", &mac.key);
    unsigned.sig = off.sig.clone();
    assert_eq!(
        pin.apply(USER, Some(&unsigned), &entries).refused,
        Some(Refusal::BadSignature)
    );

    // A rewind (an older seq) is refused.
    let replay = lock(&mac, 1, 1, Some(&RecoveryCode::from_bytes(&[1; 15])));
    assert_eq!(
        pin.apply(USER, Some(&replay), &entries).refused,
        Some(Refusal::Stale)
    );

    // An intruder the edge self-approves as the root of a new generation
    // isn't trusted to sign it.
    self_approve(&mut intruder, 2);
    let takeover = lock(&intruder, 2, 9, None);
    let entries2 = vec![
        mac.entry.clone(),
        phone.entry.clone(),
        intruder.entry.clone(),
    ];
    assert_eq!(
        pin.apply(USER, Some(&takeover), &entries2).refused,
        Some(Refusal::Untrusted)
    );
    assert_eq!(
        ids(pin.apply(USER, None, &entries2).approved.as_ref().unwrap()),
        ["mac", "phone"]
    );

    // A real lock off, signed by the phone the host trusts, is taken.
    let off = LockRecord::signed(USER, false, 1, 2, "mac", None, "phone", &phone.key);
    let applied = pin.apply(USER, Some(&off), &entries);
    assert_eq!(applied.refused, None);
    assert_eq!(applied.approved, None);
    assert!(!pin.locked());
}

#[test]
fn a_reset_from_a_trusted_device_starts_a_new_generation() {
    let mut mac = dev("mac", "computer");
    let mut phone = dev("phone", "phone");
    self_approve(&mut mac, 1);
    approve(&mac, 1, &mut phone);
    let mut pin = LockPin::default();
    pin.apply(
        USER,
        Some(&lock(&mac, 1, 1, None)),
        &[mac.entry.clone(), phone.entry.clone()],
    );
    // The phone resets: it is the new root, and the mac must be approved again.
    self_approve(&mut phone, 2);
    let reset = lock(&phone, 2, 2, None);
    let entries = vec![mac.entry.clone(), phone.entry.clone()];
    let applied = pin.apply(USER, Some(&reset), &entries);
    assert_eq!(applied.refused, None);
    assert_eq!(ids(applied.approved.as_ref().unwrap()), ["phone"]);
    // Nothing to re-approve across a reset.
    let previous = LockPin {
        record: Some(lock(&mac, 1, 1, None)),
        trusted: BTreeMap::new(),
        ..LockPin::default()
    };
    assert!(LockPin::orphans(&previous, &reset, &BTreeSet::new(), &entries).is_empty());
}

#[test]
fn a_signed_out_approver_leaves_orphans_to_re_approve_but_nothing_new() {
    let mut mac = dev("mac", "computer");
    let mut old = dev("old", "phone");
    let mut laptop = dev("laptop", "computer");
    let mut later = dev("later", "computer");
    self_approve(&mut mac, 1);
    approve(&mac, 1, &mut old);
    approve(&old, 1, &mut laptop);
    let record = lock(&mac, 1, 1, None);
    let mut pin = LockPin::default();
    pin.apply(
        USER,
        Some(&record),
        &[mac.entry.clone(), old.entry.clone(), laptop.entry.clone()],
    );
    let previous = pin.clone();
    // The old phone signs out, and (with its key) approves one more device.
    approve(&old, 1, &mut later);
    let mut gone = old.entry.clone();
    gone.revoked = true;
    let entries = vec![
        mac.entry.clone(),
        gone,
        laptop.entry.clone(),
        later.entry.clone(),
    ];
    let applied = pin.apply(USER, None, &entries);
    let approved = applied.approved.unwrap();
    assert_eq!(ids(&approved), ["mac"]);
    let orphans: Vec<&str> = LockPin::orphans(&previous, &record, &approved, &entries)
        .iter()
        .map(|e| e.device_id.as_str())
        .collect();
    assert_eq!(orphans, ["laptop"]);
}

#[test]
fn a_first_read_takes_the_directory_s_record_when_it_checks_out() {
    let mut mac = dev("mac", "computer");
    self_approve(&mut mac, 1);
    let mut record = lock(&mac, 1, 1, None);
    record.sig = b64(&[0; 64]);
    let mut pin = LockPin::default();
    let applied = pin.apply(USER, Some(&record), &[mac.entry.clone()]);
    assert_eq!(applied.refused, Some(Refusal::BadSignature));
    assert_eq!(applied.approved, None);
    // The lock's root must approve itself in the record it signs.
    let unapproved = dev("mac", "computer");
    let applied = pin.apply(USER, Some(&lock(&mac, 1, 1, None)), &[unapproved.entry]);
    assert_eq!(applied.refused, Some(Refusal::NotInChain));
}

/// EC-2: on an account whose lock is off, a token holder publishes a device
/// and turns the lock on with itself as root. A host that knew the account
/// before doesn't pin that; it asks, and the person can accept it here.
#[test]
fn turning_the_lock_on_needs_a_device_the_host_knew_before() {
    let mut mac = dev("mac", "computer");
    let mut phone = dev("phone", "phone");
    let mut intruder = dev("intruder", "computer");
    let mut pin = LockPin::default();
    // The first read (lock off) vouches for the devices listed then.
    let before = vec![mac.entry.clone(), phone.entry.clone()];
    let applied = pin.apply(USER, None, &before);
    assert!(applied.changed && pin.seeded);
    assert_eq!(applied.approved, None);
    assert_eq!(
        pin.vouched.keys().map(String::as_str).collect::<Vec<_>>(),
        ["mac", "phone"]
    );

    // The intruder joins, then turns the lock on with itself as root.
    self_approve(&mut intruder, 1);
    let takeover = lock(&intruder, 1, 1, None);
    let entries = vec![
        mac.entry.clone(),
        phone.entry.clone(),
        intruder.entry.clone(),
    ];
    let applied = pin.apply(USER, Some(&takeover), &entries);
    assert_eq!(applied.refused, Some(Refusal::Unconfirmed));
    assert_eq!(applied.approved, None, "the host stays as it was, lock off");
    assert!(!pin.locked());
    // Its own engine signed it: that one takes it (it's the root).
    let mut own = LockPin::default();
    own.apply(USER, None, &before);
    assert_eq!(
        own.apply_as(USER, Some(&takeover), &entries, Some("intruder"))
            .refused,
        None
    );

    // The person accepts it on this computer: the next read pins it.
    pin.confirm(&takeover);
    let applied = pin.apply(USER, Some(&takeover), &entries);
    assert_eq!(applied.refused, None);
    assert_eq!(ids(applied.approved.as_ref().unwrap()), ["intruder"]);
    assert_eq!(pin.confirmed, None);

    // A device the host knew before turns it on: taken without asking.
    let mut pin = LockPin::default();
    pin.apply(USER, None, &before);
    self_approve(&mut mac, 1);
    approve(&mac, 1, &mut phone);
    let on = lock(&mac, 1, 1, None);
    let entries = vec![mac.entry.clone(), phone.entry.clone()];
    let applied = pin.apply(USER, Some(&on), &entries);
    assert_eq!(applied.refused, None);
    assert_eq!(ids(applied.approved.as_ref().unwrap()), ["mac", "phone"]);
}

/// F3-3: an off record with a huge `seq` would refuse every later record.
/// While the pin isn't on there is nothing to turn off, so it changes
/// nothing, and a later record that turns the lock on still counts.
#[test]
fn an_off_record_is_ignored_while_the_pin_is_not_on() {
    let mut mac = dev("mac", "computer");
    let mut pin = LockPin::default();
    pin.apply(USER, None, &[mac.entry.clone()]);
    let brick = LockRecord::signed(
        USER,
        false,
        (1 << 40) - 1,
        (1 << 40) - 1,
        "mac",
        None,
        "mac",
        &mac.key,
    );
    let applied = pin.apply(USER, Some(&brick), &[mac.entry.clone()]);
    assert_eq!(applied.refused, None);
    assert_eq!(pin.record, None);
    self_approve(&mut mac, 1);
    let on = lock(&mac, 1, 1, None);
    let applied = pin.apply(USER, Some(&on), &[mac.entry.clone()]);
    assert_eq!(applied.refused, None);
    assert!(pin.locked());
    // While it's on, an off record from a trusted device still turns it off.
    let off = LockRecord::signed(USER, false, 1, 2, "mac", None, "mac", &mac.key);
    pin.apply(USER, Some(&off), &[mac.entry.clone()]);
    assert_eq!(pin.record.as_ref(), Some(&off));
}

/// F3-6: a Cloud computer has no screen to accept a lock on; it vouches for
/// the computer paired with it by code with `admin` (its controller).
#[test]
fn a_cloud_computer_vouches_for_its_controller() {
    let mut mac = dev("mac", "computer");
    let laptop = dev("laptop", "computer");
    let mut pin = LockPin::default();
    // The box first read the account when only the laptop was listed.
    pin.apply(USER, None, &[laptop.entry.clone()]);
    self_approve(&mut mac, 1);
    let on = lock(&mac, 1, 1, None);
    let entries = vec![laptop.entry.clone(), mac.entry.clone()];
    let mut held = pin.clone();
    let applied = held.apply_vouching(USER, Some(&on), &entries, None, &BTreeSet::new());
    assert_eq!(applied.refused, Some(Refusal::Unconfirmed));
    let controllers: BTreeSet<String> = [mac.entry.public_key.clone()].into();
    let applied = pin.apply_vouching(USER, Some(&on), &entries, None, &controllers);
    assert_eq!(applied.refused, None);
    assert_eq!(ids(applied.approved.as_ref().unwrap()), ["mac"]);
}

#[test]
fn co_signatures_and_declines_have_domains_of_their_own() {
    let mac = dev("mac", "computer");
    let record = lock(&mac, 1, 1, None);
    let cosign = cosign_message(USER, &record);
    assert!(cosign.starts_with("halterio-account-lock-cosign-v1\n"));
    assert_eq!(
        cosign.split_once('\n').unwrap().1,
        lock_message(USER, &record).split_once('\n').unwrap().1
    );
    assert_eq!(
        decline_message(USER, "mac"),
        "halterio-account-lock-decline-v1\nuser_01JVECTOR\nmac"
    );
    let sig = sign_decline(&mac.key, USER, "mac");
    assert!(verify_b64(
        mac.entry.signing_key.as_deref().unwrap(),
        &decline_message(USER, "mac"),
        &sig
    ));
}

#[test]
fn devices_trusted_under_a_lock_may_turn_it_on_again() {
    let mut mac = dev("mac", "computer");
    let mut laptop = dev("laptop", "computer");
    let mut pin = LockPin::default();
    pin.apply(USER, None, &[mac.entry.clone()]);
    self_approve(&mut mac, 1);
    approve(&mac, 1, &mut laptop);
    let entries = vec![mac.entry.clone(), laptop.entry.clone()];
    pin.apply(USER, Some(&lock(&mac, 1, 1, None)), &entries);
    // The laptop (approved under the lock) turns it off, later on again.
    let off = LockRecord::signed(USER, false, 1, 2, "mac", None, "laptop", &laptop.key);
    assert_eq!(pin.apply(USER, Some(&off), &entries).refused, None);
    assert!(pin.vouched.contains_key("laptop"));
    self_approve(&mut laptop, 2);
    let again = lock(&laptop, 2, 3, None);
    let entries = vec![mac.entry.clone(), laptop.entry.clone()];
    assert_eq!(pin.apply(USER, Some(&again), &entries).refused, None);
    assert!(pin.locked());
}

#[test]
fn forgetting_the_pin_here_asks_again_before_pinning() {
    let mut mac = dev("mac", "computer");
    let mut pin = LockPin::default();
    pin.apply(USER, None, &[mac.entry.clone()]);
    self_approve(&mut mac, 1);
    let on = lock(&mac, 1, 1, None);
    pin.apply(USER, Some(&on), &[mac.entry.clone()]);
    assert!(pin.locked());
    pin.forget();
    assert!(!pin.locked() && pin.seeded && pin.vouched.is_empty());
    let applied = pin.apply(USER, Some(&on), &[mac.entry.clone()]);
    assert_eq!(applied.refused, Some(Refusal::Unconfirmed));
    assert_eq!(applied.approved, None);
    pin.confirm(&on);
    assert_eq!(
        pin.apply(USER, Some(&on), &[mac.entry.clone()]).refused,
        None
    );
    assert!(pin.locked());
}

/// A pin saved before the vouching rule (`seeded` absent) is seeded from the
/// directory copy the host kept, not from the read that brings the record.
#[test]
fn an_older_pin_is_seeded_from_the_copy_it_kept() {
    let mac = dev("mac", "computer");
    let mut intruder = dev("intruder", "computer");
    let old: LockPin = serde_json::from_value(json!({})).unwrap();
    assert!(!old.seeded);
    let mut pin = old;
    pin.seed(&[mac.entry.clone()]);
    self_approve(&mut intruder, 1);
    let takeover = lock(&intruder, 1, 1, None);
    let applied = pin.apply(
        USER,
        Some(&takeover),
        &[mac.entry.clone(), intruder.entry.clone()],
    );
    assert_eq!(applied.refused, Some(Refusal::Unconfirmed));
    // Seeding under a lock vouches for nobody: who it trusts counts once it's off.
    let mut locked = LockPin {
        record: Some(takeover.clone()),
        ..LockPin::default()
    };
    locked.seed(&[mac.entry.clone(), intruder.entry.clone()]);
    assert!(locked.seeded && locked.vouched.is_empty());
}

/// The cross-language vector (`tests/vectors/account-lock.json`): the edge
/// and the web app build the same messages, accept the same signatures, and
/// approve the same devices.
#[test]
fn account_lock_vectors() {
    let mut mac = dev("mac", "computer");
    let mut phone = dev("phone", "phone");
    let mut browser = dev("browser", "browser");
    let mut cloud = dev("cloud", "cloud");
    let mut laptop = dev("laptop", "computer");
    let mut intruder = dev("intruder", "computer");
    let mut stale = dev("stale", "computer");
    let mut old = dev("old", "phone");
    let mut orphan = dev("orphan", "computer");
    let code = RecoveryCode::from_bytes(&seed("recovery")[..15].try_into().unwrap());
    self_approve(&mut mac, 2);
    approve(&mac, 2, &mut phone);
    approve(&phone, 2, &mut browser);
    approve(&mac, 2, &mut cloud);
    laptop.entry.approved_by = Some(sign_approval(
        &code.signing_key(),
        USER,
        2,
        RECOVERY_APPROVER,
        &laptop.entry.subject(),
    ));
    laptop.entry.admission = 1;
    self_approve(&mut intruder, 2);
    approve(&mac, 1, &mut stale);
    approve(&mac, 2, &mut old);
    approve(&old, 2, &mut orphan);
    old.entry.revoked = true;
    // A second admission: the approval binds it.
    phone.entry.admission = 1;
    let record = lock(&mac, 2, 3, Some(&code));
    let all = [
        &mac, &phone, &browser, &cloud, &laptop, &intruder, &stale, &old, &orphan,
    ];
    let entries: Vec<ChainEntry> = all.iter().map(|d| d.entry.clone()).collect();
    let approved = approved_ids(USER, &record, &entries);
    assert_eq!(
        ids(&approved),
        ["browser", "cloud", "laptop", "mac", "phone"]
    );
    let revocation = sign_revocation(&mac.key, USER, "old", 1, "mac");
    let readmitted = Subject {
        admission: 2,
        ..phone.entry.subject()
    };
    let readmit_approval = sign_approval(&mac.key, USER, 2, "mac", &readmitted);
    crate::noise::vectors::check_vector(
        "account-lock.json",
        &json!({
            "userId": USER,
            "signingSeeds": all.iter().filter(|d| d.entry.signing_key.is_some()).map(|d| (d.entry.device_id.clone(), hex(d.key.seed()))).collect::<BTreeMap<_, _>>(),
            "entries": entries,
            "lock": record,
            "lockMessage": lock_message(USER, &record),
            "approved": approved,
            "approvalMessages": entries.iter().filter_map(|e| e.approved_by.as_ref().map(|a| (e.device_id.clone(), approval_message(USER, a.generation, &a.device_id, &e.subject())))).collect::<BTreeMap<_, _>>(),
            "readmit": {
                "subject": { "deviceId": readmitted.device_id, "kind": readmitted.kind, "publicKey": readmitted.public_key, "signingKey": readmitted.signing_key, "admission": readmitted.admission },
                "message": approval_message(USER, 2, "mac", &readmitted),
                "approval": readmit_approval,
            },
            "revocation": {
                "deviceId": "old",
                "admission": 1,
                "by": "mac",
                "message": revocation_message(USER, "old", 1, "mac"),
                "sig": revocation,
            },
            "cosign": {
                "message": cosign_message(USER, &record),
                "sig": b64(&mac.key.sign(cosign_message(USER, &record).as_bytes())),
            },
            "decline": {
                "deviceId": "phone",
                "message": decline_message(USER, "phone"),
                "sig": sign_decline(&phone.key, USER, "phone"),
            },
            "joinCodes": entries.iter().map(|e| (e.device_id.clone(), e.join_code())).collect::<BTreeMap<_, _>>(),
            "recovery": {
                "code": code.display(),
                "typed": code.display().to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l"),
                "publicKey": code.public_key(),
            },
        }),
    );
}
