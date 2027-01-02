//! The device window's library: the machines this computer knows, connected or
//! not. Being listed admits nothing: a connection has its usual checks.
use super::*;
use crate::text_options_ui::text_button;
use lasercraft::{
    device::{AddressChange, ConnectionState, KnownMachine},
    device_discovery::DiscoveryPhase,
};
use lasercraft_ui_model::device_connection::device_ip_address;

/// What the library shows and waits for.
#[derive(Default)]
pub(super) struct DeviceLibrary {
    pub(super) shown: bool,
    /// `None` until the list is read.
    pub(super) machines: Option<Vec<KnownMachine>>,
    /// The machine whose removal is asked about.
    removing: Option<String>,
    /// The machine whose address is being typed.
    pub(super) address: Option<(String, Entity<InputState>)>,
    busy: bool,
    /// The last outcome, and whether it is a problem.
    pub(super) said: Option<(String, bool)>,
    /// Put the keyboard in the address field at the next frame.
    focus_address: bool,
}

const DEFAULT_NAME: &str = "xTool M1 Ultra";

impl Studio {
    pub(super) fn show_device_library(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.device_connection.library = DeviceLibrary {
            shown,
            ..DeviceLibrary::default()
        };
        if shown {
            self.read_device_library(cx);
        }
        cx.notify();
    }

    fn read_device_library(&mut self, cx: &mut Context<Self>) {
        let handle = self.handle.clone();
        let read = cx
            .background_executor()
            .spawn(async move { handle.known_machines() });
        cx.spawn(async move |view, cx| {
            let machines = read.await;
            let _ = view.update(cx, |studio, cx| {
                let library = &mut studio.device_connection.library;
                match machines {
                    Ok(machines) => library.machines = Some(machines),
                    Err(error) => library.said = Some((error.message, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `work` away from the window, says what came of it, and reads the
    /// list again.
    fn library_work<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&SessionHandle) -> Result<T, lasercraft::automation::ActionError>
        + Send
        + 'static,
        done: impl FnOnce(&mut Studio, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.device_connection.library.busy {
            return;
        }
        self.device_connection.library.busy = true;
        self.device_connection.library.said = None;
        let handle = self.handle.clone();
        let task = cx.background_executor().spawn(async move { work(&handle) });
        cx.spawn(async move |view, cx| {
            let outcome = task.await;
            let _ = view.update(cx, |studio, cx| {
                studio.device_connection.library.busy = false;
                match outcome {
                    Ok(value) => done(studio, value, cx),
                    Err(error) => {
                        studio.device_connection.library.said = Some((error.message, true));
                    }
                }
                studio.read_device_library(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn connect_from_library(&mut self, machine: &KnownMachine, cx: &mut Context<Self>) {
        let connection = self.handle.device().connection.clone();
        if connection.state == ConnectionState::Connected {
            self.device_connection.library.said = Some((
                "Disconnect the current device from its menu before connecting another device."
                    .into(),
                true,
            ));
            cx.notify();
            return;
        }
        self.invalidate_frame_candidate();
        self.invalidate_upload_candidate();
        let (key, epoch) = (machine.key.clone(), connection.epoch);
        let name = machine.name.clone().unwrap_or_else(|| DEFAULT_NAME.into());
        self.library_work(
            move |handle| handle.connect_known_machine(&key, epoch),
            |studio, connection, _| {
                studio.device_connection.state.connected_name = Some((connection.epoch, name));
                studio.device_connection.library.said =
                    Some((tr("Connecting… The state follows here.").into(), false));
            },
            cx,
        );
    }

    fn type_library_address(
        &mut self,
        machine: &KnownMachine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = machine.next_address.unwrap_or(machine.address).to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(now)
                .validate(|text, _| text.len() <= 64)
        });
        let library = &mut self.device_connection.library;
        library.removing = None;
        library.said = None;
        library.address = Some((machine.key.clone(), input));
        library.focus_address = true;
        cx.notify();
    }

    fn save_library_address(&mut self, cx: &mut Context<Self>) {
        let Some((key, input)) = self.device_connection.library.address.clone() else {
            return;
        };
        let ip = match device_ip_address(&input.read(cx).value()) {
            Ok(ip) => ip,
            Err(error) => {
                self.device_connection.library.said = Some((error.into(), true));
                cx.notify();
                return;
            }
        };
        self.library_work(
            move |handle| handle.change_known_address(&key, ip),
            move |studio, change, _| {
                let library = &mut studio.device_connection.library;
                let (text, wrong) = match change {
                    AddressChange::SameMachine => (
                        tr("The machine answered at this address. Press Connect to use it there.")
                            .to_string(),
                        false,
                    ),
                    AddressChange::Unchanged => {
                        (tr("This is the address already known.").to_string(), false)
                    }
                    AddressChange::NoAnswer => (
                        t!(
                            "Nothing answers at {address} yet. Lasercraft looks there first each time it connects this machine.",
                            address = ip
                        ),
                        false,
                    ),
                    AddressChange::OtherMachine => (
                        tr("Another machine is at this address, so nothing was changed.")
                            .to_string(),
                        true,
                    ),
                };
                library.said = Some((text, wrong));
                if change != AddressChange::OtherMachine {
                    library.address = None;
                }
            },
            cx,
        );
    }

    fn forget_library_machine(&mut self, key: String, cx: &mut Context<Self>) {
        self.device_connection.library.removing = None;
        self.library_work(
            move |handle| handle.forget_machine(&key),
            |studio, (), _| {
                studio.device_connection.library.said = Some((
                    tr("Machine removed. Connecting it again asks for your trust first.").into(),
                    false,
                ));
            },
            cx,
        );
    }

    /// Whether a machine is connected or seen, and if that is good news.
    fn library_state(&self, machine: &KnownMachine) -> (&'static str, bool) {
        let device = self.handle.device();
        // The chosen machine is the one a connection is about.
        if machine.mine && device.connection.configured {
            match device.connection.state {
                ConnectionState::Connected => return ("Connected", true),
                ConnectionState::Connecting => return ("Connecting…", false),
                ConnectionState::Disconnecting => return ("Disconnecting…", false),
                _ => {}
            }
        }
        let snapshot = self.device_connection.state.snapshot.as_ref();
        let at = [Some(machine.address), machine.next_address];
        let found = snapshot.is_some_and(|snapshot| {
            (snapshot.candidates.iter()).any(|found| at.contains(&Some(found.address.into())))
        });
        if found {
            return ("Found on the network", true);
        }
        let searching = self.device_connection.state.pending
            || snapshot.is_none_or(|snapshot| snapshot.phase == DiscoveryPhase::Searching);
        if searching {
            ("Searching…", false)
        } else {
            ("Not found on the network", false)
        }
    }

    pub(super) fn device_library_content(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if std::mem::take(&mut self.device_connection.library.focus_address)
            && let Some((_, input)) = &self.device_connection.library.address
        {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        let library = &self.device_connection.library;
        let muted = |text: String| {
            div()
                .whitespace_normal()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child(text)
        };
        let mut list = div()
            .id("device-library-list")
            .debug_selector(|| "device-library-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.));
        match &library.machines {
            None => list = list.child(muted(tr("Reading the list…").into())),
            Some(machines) => {
                for (index, machine) in machines.iter().enumerate() {
                    list = list.child(self.library_machine(index, machine, cx));
                }
                if machines.is_empty() {
                    // My machine can be described before the first connection.
                    if self.owned().is_some_and(|items| !items.is_empty()) {
                        list = list.child(
                            library_row()
                                .debug_selector(|| "device-library-described".into())
                                .child(tr("My machine"))
                                .child(muted(
                                    tr("Described in My machine, never connected from this computer.")
                                        .into(),
                                ))
                                .child(div().flex().child(self.library_my_machine("none", cx))),
                        );
                    }
                    list = list.child(
                        div()
                            .debug_selector(|| "device-library-empty".into())
                            .p(px(12.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(tr("No known machine yet."))
                            .child(muted(
                                tr("To add one, turn it on, choose it in My devices and press Connect, or use IP connection there. It is listed here once you have trusted it.")
                                    .into(),
                            )),
                    );
                }
            }
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(list)
            .children(library.said.as_ref().map(|(text, wrong)| {
                div()
                    .debug_selector(|| "device-library-said".into())
                    .flex_shrink_0()
                    .whitespace_normal()
                    .text_size(px(12.))
                    .text_color(rgb(if *wrong {
                        palette().danger
                    } else {
                        palette().text_muted
                    }))
                    .child(tr_text(text))
            }))
    }

    fn library_my_machine(&self, id: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        text_button(format!("device-library-mine-{id}"), "My machine…", false).on_click(
            cx.listener(|this, _, window, cx| {
                this.close_devices(window, cx);
                this.open_my_machine(window, cx);
                cx.notify();
            }),
        )
    }

    fn library_machine(&self, index: usize, machine: &KnownMachine, cx: &mut Context<Self>) -> Div {
        let library = &self.device_connection.library;
        let (state, good) = self.library_state(machine);
        let connected =
            machine.mine && self.handle.device().connection.state == ConnectionState::Connected;
        let name = machine.name.clone().unwrap_or_else(|| DEFAULT_NAME.into());
        let model = match machine.laser {
            Some(laser) => t!("M1 Ultra · last laser {n} W", n = laser.code()),
            None => tr("M1 Ultra · no laser read yet").to_string(),
        };
        let address = match machine.next_address {
            Some(next) => t!(
                "{now}, waiting at {next}",
                now = machine.address,
                next = next
            ),
            None => machine.address.to_string(),
        };
        let small = |text: String| {
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child(text)
        };
        let (connect, change) = (machine.clone(), machine.clone());
        let key = machine.key.clone();
        let mut row = library_row()
            .debug_selector(move || format!("device-library-{index}"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().min_w_0().truncate().child(name))
                    .when(machine.mine, |line| {
                        line.child(
                            div()
                                .px(px(5.))
                                .rounded(px(4.))
                                .text_size(px(11.))
                                .bg(rgb(palette().accent_soft))
                                .child(tr("My machine")),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(rgb(if good {
                                palette().success
                            } else {
                                palette().text_muted
                            }))
                            .child(tr(state)),
                    ),
            )
            .child(small(model))
            .child(small(address))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .when(!connected, |buttons| {
                        buttons.child(
                            text_button(
                                format!("device-library-connect-{index}"),
                                "Connect",
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.connect_from_library(&connect, cx);
                                },
                            )),
                        )
                    })
                    .when(machine.mine, |buttons| {
                        buttons.child(self.library_my_machine(&index.to_string(), cx))
                    })
                    .when(!connected, |buttons| {
                        buttons
                            .child(
                                text_button(
                                    format!("device-library-address-{index}"),
                                    "Change the address",
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.type_library_address(&change, window, cx);
                                    },
                                )),
                            )
                            .child(
                                text_button(
                                    format!("device-library-remove-{index}"),
                                    "Remove…",
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let library = &mut this.device_connection.library;
                                        library.address = None;
                                        library.said = None;
                                        library.removing = Some(key.clone());
                                        cx.notify();
                                    },
                                )),
                            )
                    }),
            );
        if let Some((_, input)) = (library.address.as_ref()).filter(|(key, _)| *key == machine.key)
        {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .debug_selector(|| "device-library-address-field".into())
                            .w(px(170.))
                            .h(px(32.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .border_1()
                            .border_color(rgb(palette().border))
                            .rounded(px(5.))
                            .child(div().flex_1().min_w_0().child(Input::new(input))),
                    )
                    .child(
                        text_button("device-library-address-save", "Use this address", false)
                            .on_click(cx.listener(|this, _, _, cx| this.save_library_address(cx))),
                    )
                    .when(library.busy, |line| {
                        line.child(small(
                            tr("Looking for your machine at this address…").into(),
                        ))
                    }),
            );
        }
        if library.removing.as_ref() == Some(&machine.key) {
            let key = machine.key.clone();
            row = row.child(
                div()
                    .p(px(8.))
                    .rounded(px(5.))
                    .bg(rgb(palette().warning_soft))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .child(div().whitespace_normal().child(tr(
                        "Remove this machine from the list? Lasercraft forgets its address and your trust in it. What is ticked in My machine stays.",
                    )))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                text_button("device-library-remove-yes", "Remove it", false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.forget_library_machine(key.clone(), cx);
                                    })),
                            )
                            .child(
                                text_button("device-library-remove-no", "Keep it", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.device_connection.library.removing = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        row
    }
}

fn library_row() -> Div {
    div()
        .border_1()
        .border_color(rgb(palette().divider))
        .rounded(px(7.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(5.))
}
