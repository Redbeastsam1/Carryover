use carryover_types::*;
use engine::{Engine, MockEngine};

async fn events(cmd: EngineCommand) -> Vec<Event> {
    let mut rx = MockEngine.submit(cmd);
    let mut result = vec![];
    while let Some(e) = rx.recv().await {
        result.push(e)
    }
    result
}

async fn preview() -> Plan {
    let result = events(EngineCommand::Plan(PlanRequest {
        from: "vanilla".into(),
        to: "prism".into(),
        include: vec![Category::Options, Category::Worlds],
    }))
    .await;
    assert!(matches!(
        result.as_slice(),
        [
            Event::Warning(Warning::Downgrade { .. }),
            Event::Warning(Warning::DestinationExists { .. }),
            Event::PlanReady(_),
            Event::Completed
        ]
    ));
    match &result[2] {
        Event::PlanReady(plan) => plan.clone(),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn review_and_execute() {
    let mut p = preview().await;
    assert_eq!(p, preview().await);
    p.actions[1].selected = false;
    let expected = p.actions[0].clone();
    let result = events(EngineCommand::Execute(p)).await;
    let [Event::Stage(Stage::Backup), Event::Stage(Stage::Execute), progress @ .., Event::Stage(Stage::Verify), Event::Report(report), Event::Completed] =
        result.as_slice()
    else {
        panic!("unexpected execution stream: {result:?}")
    };
    assert_eq!(progress.len(), 3);
    for (event, bytes) in progress
        .iter()
        .zip([0, expected.size_bytes / 2, expected.size_bytes])
    {
        assert_eq!(
            event,
            &Event::Progress {
                action_id: expected.id.clone(),
                done: bytes,
                total: expected.size_bytes,
                unit: ProgressUnit::Bytes
            }
        );
    }
    assert_eq!(report.completed, [expected.id]);
    let snapshot_id = report.snapshot_id.clone().unwrap();
    assert!(matches!(
        events(EngineCommand::Undo { snapshot_id }).await.as_slice(),
        [
            Event::Stage(Stage::Undo),
            Event::Report(_),
            Event::Completed
        ]
    ));
}

#[tokio::test]
async fn reject_modified_destination() {
    let mut p = preview().await;
    p.actions[0].destination = "elsewhere".into();
    assert_eq!(
        events(EngineCommand::Execute(p)).await,
        [Event::Error(EngineError::InvalidPlan)]
    );
}

#[tokio::test]
async fn discovery_and_errors() {
    assert!(
        matches!(events(EngineCommand::Instances).await.as_slice(),[Event::Instances(rows),Event::Completed] if rows.len()==3)
    );
    assert!(
        matches!(events(EngineCommand::Mods{instance:"prism".into()}).await.as_slice(),[Event::Mods(rows),Event::Completed] if rows.iter().any(|m|matches!(m.status,UpdateStatus::Available{..})))
    );
    assert_eq!(
        events(EngineCommand::Mods {
            instance: "missing".into()
        })
        .await,
        [Event::Error(EngineError::UnknownInstance("missing".into()))]
    );
}
