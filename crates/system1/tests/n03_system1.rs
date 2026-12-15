use orbist_system1::*;

fn computer() -> Config {
    Config::default()
}
#[test]
fn reject_invalid_chains_and_limits() {
    let mut chain = |targets: Vec<Target>| {
        resolve(
            &computer(),
            &Overrides {
                chain: Some(targets),
                ..Overrides::default()
            },
        )
    };
    for invalid in [
        vec![],
        vec![Target::OpenRouterJev],
        vec![Target::CheapestSlotted, Target::OpenRouterJev],
        vec![
            Target::OpenRouterJev,
            Target::OpenRouterJev,
            Target::CheapestSlotted,
        ],
    ] {
        assert_eq!(chain(invalid), Err(ConfigError::Chain));
    }
    assert!(chain(vec![Target::CloudflareClef, Target::CheapestSlotted]).is_ok());
    let base = computer().limits;
    for broken in [
        Limits {
            prompt_bytes: 0,
            ..base
        },
        Limits {
            output_bytes: 0,
            ..base
        },
        Limits {
            schema_bytes: 1_048_577,
            ..base
        },
        Limits {
            deadline_ms: 0,
            ..base
        },
        Limits {
            deadline_ms: 60_001,
            ..base
        },
    ] {
        let limits = Overrides {
            limits: Some(broken),
            ..Overrides::default()
        };
        assert_eq!(resolve(&computer(), &limits), Err(ConfigError::Limits));
    }
    let edge = Limits {
        prompt_bytes: 1,
        output_bytes: 1_048_576,
        schema_bytes: 1,
        deadline_ms: 60_000,
    };
    let kept = resolve(
        &computer(),
        &Overrides {
            limits: Some(edge),
            ..Overrides::default()
        },
    );
    assert_eq!(kept.map(|c| c.limits), Ok(edge));
}
#[test]
fn clamp_to_managed_ceilings_and_harness_limits() {
    let asked = Limits {
        prompt_bytes: 9000,
        output_bytes: 60_000,
        schema_bytes: 90_000,
        deadline_ms: 5000,
    };
    let overrides = Overrides {
        limits: Some(asked),
        compress: Some(true),
        ..Overrides::default()
    };
    let managed = Limits {
        prompt_bytes: 8000,
        output_bytes: 100_000,
        schema_bytes: 40_000,
        deadline_ms: 2500,
    };
    let harness = Limits {
        prompt_bytes: 5000,
        output_bytes: 30_000,
        schema_bytes: 100_000,
        deadline_ms: 9000,
    };
    let open = resolve_within(&computer(), &overrides, &Bounds::default()).unwrap();
    assert_eq!(open.limits, asked);
    assert_eq!(resolve(&computer(), &overrides).unwrap(), open);
    let capped = |bounds: Bounds| resolve_within(&computer(), &overrides, &bounds).unwrap();
    assert_eq!(
        capped(Bounds {
            managed: Some(managed),
            harness: None
        })
        .limits,
        Limits {
            prompt_bytes: 8000,
            output_bytes: 60_000,
            schema_bytes: 40_000,
            deadline_ms: 2500
        }
    );
    let both = capped(Bounds {
        managed: Some(managed),
        harness: Some(harness),
    });
    assert_eq!(
        both.limits,
        Limits {
            prompt_bytes: 5000,
            output_bytes: 30_000,
            schema_bytes: 40_000,
            deadline_ms: 2500
        }
    );
    assert!(both.compress);
    let invalid = Bounds {
        managed: Some(Limits {
            prompt_bytes: 0,
            ..managed
        }),
        harness: None,
    };
    assert_eq!(
        resolve_within(&computer(), &overrides, &invalid),
        Err(ConfigError::Limits)
    );
}
#[test]
fn preset_text_is_exact_and_opt_in() {
    assert_eq!(preset(false), "");
    assert_eq!(
        preset(true),
        "Keep prose concise. Reuse existing code and standard libraries. Make the smallest complete change. Preserve explicit requirements, validation, safety and accessibility."
    );
    assert!(preset(true).len() < Config::default().limits.prompt_bytes as usize);
}
