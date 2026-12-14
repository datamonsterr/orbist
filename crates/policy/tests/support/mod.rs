use std::collections::BTreeMap;

use orbist_policy::Operation;

pub fn export() -> Operation {
    Operation {
        actor: "crew".into(),
        project: "alpha".into(),
        task: "t1".into(),
        attempt: "1".into(),
        step: "publish".into(),
        pin: "home".into(),
        selection: "codex/main/model".into(),
        action: "export".into(),
        command_revision: 3,
        inputs: BTreeMap::from([("file".into(), "report.md".into())]),
        data_version: "d1".into(),
        scope: "report".into(),
        destination: "forge".into(),
        policy_revision: 1,
        config_revision: 1,
        secrets: BTreeMap::from([("forge-token".into(), 7)]),
    }
}
