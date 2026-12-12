use carryover_types::{EngineCommand, Event};
use engine::{Engine, MockEngine};
use slint::ComponentHandle;

slint::slint! {
    #[edition = "1.19"]
    export component MainWindow inherits Window {
        title: "Carryover";
        width: 400px;
        height: 220px;
        in property <[string]> instances;
        VerticalLayout {
            padding: 20px;
            for name in instances: Text { text: name; }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let window = MainWindow::new()?;
    let weak = window.as_weak();
    let worker = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?
            .block_on(async move {
                let mut events = MockEngine::default().submit(EngineCommand::Instances);
                while let Some(event) = events.recv().await {
                    if let Event::Instances(rows) = event {
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            let names = rows
                                .into_iter()
                                .map(|i| {
                                    format!("{} · {} · {:?}", i.name, i.version.release, i.loader)
                                        .into()
                                })
                                .collect::<Vec<slint::SharedString>>();
                            ui.set_instances(slint::ModelRc::new(slint::VecModel::from(names)));
                        });
                        break;
                    }
                }
            });
        Ok::<_, std::io::Error>(())
    });
    window.run()?;
    worker.join().map_err(|_| "engine thread panicked")??;
    Ok(())
}
