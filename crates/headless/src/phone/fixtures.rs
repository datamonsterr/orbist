use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::Value;

use super::push::open;

#[test]
fn both_kits_pin_the_same_home() -> anyhow::Result<()> {
    let home: Value = serde_json::from_str(include_str!(
        "../../../../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures/home.json"
    ))?;
    let cert = STANDARD.decode(home["certificate"].as_str().unwrap())?;
    let pin = orbist_mobile::tls::pin(&cert.into())?;
    assert_eq!(pin, home["pin"]);
    let link = home["link"].as_str().unwrap();
    let (_, fields) = link.split_once("&key=").unwrap();
    let (fixture_pin, rest) = fields.split_once("&code=").unwrap();
    assert_eq!(pin, fixture_pin);
    let (code, also) = rest.split_once("&also=").unwrap();
    let addresses = also
        .replace("%3A", ":")
        .replace("%5B", "[")
        .replace("%5D", "]")
        .split("%2C")
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        orbist_mobile::join_link(&addresses, &pin, code),
        format!(
            "orbist://join?as=view&at={}&key={pin}&code={code}&also={}",
            addresses[0], addresses[1]
        )
    );
    Ok(())
}

#[test]
fn reject_modified_push_fixtures() -> anyhow::Result<()> {
    let examples: Value = serde_json::from_str(include_str!(
        "../../../../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures/PhonePush.json"
    ))?;
    for (field, key) in [
        ("card", "key"),
        ("reply", "key"),
        ("withdrawal", "key"),
        ("second", "secondKey"),
        ("secondWithdrawal", "secondKey"),
    ] {
        let key = examples[key].as_str().unwrap();
        let entry = &examples[field];
        let sealed = entry["sealed"].as_str().unwrap();
        let clear = open(key, sealed).unwrap();
        assert_eq!(serde_json::to_value(clear)?, entry["opens"]);
        let bytes = URL_SAFE_NO_PAD.decode(sealed)?;
        for offset in [0, 12, bytes.len() - 1] {
            let mut altered = bytes.clone();
            altered[offset] ^= 1;
            assert!(open(key, &URL_SAFE_NO_PAD.encode(altered)).is_none());
        }
    }
    Ok(())
}

#[test]
fn task_fields_match_both_kits() -> anyhow::Result<()> {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures/PhoneTaskList.generated.json"
    ))?;
    let native = &fixtures["readings"][0]["board"]["tasks"][0];
    let id = native["id"].as_str().unwrap();
    let row = orbist_protocol::PhoneTask {
        task: id.into(),
        project: native["projectId"].as_str().unwrap().into(),
        title: native["title"].as_str().unwrap().into(),
        started: native["createdAt"].as_u64().unwrap(),
        status: orbist_protocol::CrewStatus::Working,
        note: String::new(),
    };
    let actual = super::channels::task(&row);
    for field in [
        "id",
        "projectId",
        "kind",
        "title",
        "status",
        "createdAt",
        "flags",
    ] {
        assert_eq!(actual[field], native[field], "{field}");
    }
    assert_eq!(
        orbist_mobile::VERSION,
        format!("{}.0.0", orbist_protocol::HOME_MAJOR)
    );
    assert_eq!(
        orbist_protocol::Role::Phone.access(),
        orbist_protocol::Access::View
    );
    Ok(())
}
