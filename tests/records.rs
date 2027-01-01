use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{KeyPair, ML_DSA_87_SIGNING, PqdsaKeyPair};
use lines::{Store, records::RecordDocument};
use needs::{Document, Pins, Records, Signer};

fn key(byte: u8) -> PqdsaKeyPair {
    PqdsaKeyPair::from_seed(&ML_DSA_87_SIGNING, &[byte; 32]).unwrap()
}

fn sign(key: &PqdsaKeyPair, message: &[u8]) -> Vec<u8> {
    let mut sig = vec![0; 4627];
    assert_eq!(key.sign(message, &mut sig).unwrap(), sig.len());
    sig
}

#[test]
fn the_author_pin_follows_the_parsed_statement_and_retraction() {
    assert_eq!(Document::DOMAIN, "kimjooyoon/needs");
    let (ann, eve) = (key(1), key(2));
    let keys = [(Signer::Name("ann"), ann.public_key().as_ref()), (Signer::Name("eve"), eve.public_key().as_ref())];
    let start = || Records::new(Pins::fresh([1; 32], &keys), "").unwrap();
    let need = "need report by ann wants pdf \"by eve\"";
    let message = start().message(need).unwrap();
    let sig = sign(&ann, &message);
    assert!(start().verify(need, &sign(&eve, &message)).is_err());
    assert!(start().verify("need report by eve wants pdf", &sig).is_err());
    let admin = [(Signer::Admin, ann.public_key().as_ref())];
    assert!(Records::new(Pins::fresh([1; 32], &admin), "").unwrap().verify(need, &sig).is_err());
    let mut records = start().verify(need, &sig).unwrap();
    for refused in ["need bad by unknown", "retract report by eve", "product p by eve by ann", "key ann", "# note"] {
        assert!(records.message(refused).is_err(), "{refused}");
    }
    for (who, line) in [(&eve, "product p by eve gives pdf cost=1"), (&ann, "retract report by ann")] {
        let signature = sign(who, &records.message(line).unwrap());
        records = records.verify(line, &signature).unwrap();
    }
    let tip = records.tip();
    let document = records.finish(tip).unwrap();
    assert_eq!(document.get("report", |s, _| (s.by.to_owned(), s.retracted)), Some(("ann".into(), true)));
    assert_eq!(document.get("p", |s, _| (s.by.to_owned(), s.cost)), Some(("eve".into(), Some(1))));
}

#[test]
fn historical_author_keys_cannot_enroll_new_record_signers() {
    let dir = std::env::temp_dir().join(format!("needs-cutover-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("needs");
    let mut fixture = Store::<Document>::with_fixture_keys(file.to_str().unwrap(), dir.join("archive-fixtures"));
    fixture.key("ann").unwrap();
    fixture.add("need n by ann wants x").unwrap();
    let old = std::fs::read_to_string(&file).unwrap();
    let archive = digest(&SHA256, old.as_bytes()).as_ref().try_into().unwrap();
    let ann = key(3);
    let open = |name| {
        Records::new(Pins { stream: [2; 32], archive, keys: &[(Signer::Name(name), ann.public_key().as_ref())] }, &old)
            .unwrap()
    };
    let line = "retract n by ann";
    assert!(open("eve").message(line).is_err());
    let records = open("ann");
    let signed = sign(&ann, &records.message(line).unwrap());
    let end = records.verify(line, &signed).unwrap();
    let tip = end.tip();
    assert_eq!(end.finish(tip).unwrap().get("n", |s, _| s.retracted), Some(true));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), old);
    std::fs::remove_dir_all(dir).unwrap();
}
