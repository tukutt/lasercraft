//! The content of the text being edited, the warp controls, attaching text to
//! a path and the font drawer. The other text options are in `text_options_ui`.
use super::*;
use crate::number_step_ui::{NumberStep, stepped_input};
use crate::text_options_ui::text_button;
use lasercraft::app_preferences::decimal;

impl Studio {
    /// The content of the text being placed or selected, with Done and Cancel
    /// while it is edited.
    pub(super) fn text_content_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.text_creation.active;
        let detached = self
            .lead_panel()
            .is_some_and(|panel| self.panel_in_window(panel));
        let selected_spec = (!active).then(|| self.selected_standalone_text()).flatten();
        div()
            .id("text-content-toolbar")
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(px(11.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div().w_full().flex().items_center().child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        // One input drawn in two windows would redraw for ever; the main
                        // window has it then.
                        .when(active && detached, |field| {
                            field
                                .text_color(rgb(palette().text_muted))
                                .child(tr("Type the text on the canvas"))
                        })
                        .when(active && !detached, |field| {
                            field.child(self.text_creation_input(0, cx))
                        })
                        .when(!active, |field| {
                            field.child(
                                div()
                                    .id("text-selected-content")
                                    .h(px(28.))
                                    .px(px(4.))
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .rounded(px(4.))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .overflow_hidden()
                                    .child(
                                        selected_spec
                                            .map_or_else(String::new, |spec| spec.text.clone()),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_selected_text_control(
                                            TextEntryControl::Content,
                                            cx,
                                        );
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        }),
                ),
            )
            .when(active, |toolbar| {
                toolbar.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .gap(px(6.))
                        .child(
                            div()
                                .id("text-create-accept")
                                .debug_selector(|| "text-create-accept".into())
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .bg(rgb(palette().accent))
                                .text_color(rgb(palette().on_accent))
                                .cursor_pointer()
                                .child(tr("Done"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_text_creation(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("text-create-cancel")
                                .debug_selector(|| "text-create-cancel".into())
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(rgb(palette().border))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .child(tr("Cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.text_creation.busy
                                        || this.text_creation.origin.is_none()
                                    {
                                        this.cancel_text_creation(Notice::info(
                                            "Text draft cancelled",
                                        ));
                                    }
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
    /// The selected text's custom warp being edited: the outline it bends,
    /// the text's placement and the warp so far.
    pub(super) fn custom_warp_target(
        &self,
    ) -> Option<(
        &lasercraft::compound::CompoundOutline,
        lasercraft::curves::CurveTransform,
        Warp,
    )> {
        let (warp, _) = self.text_warp.as_ref()?;
        if warp.style != WarpStyle::Custom || self.text_creation.active {
            return None;
        }
        if self.selected_standalone_text()?.curve != 0. {
            return None;
        }
        self.document.shapes.iter().find_map(|shape| match shape {
            Shape::Text {
                id,
                layout,
                transform,
                ..
            } if *id == self.selected => Some((
                layout.warp_source.as_deref().unwrap_or(&layout.outline),
                *transform,
                *warp,
            )),
            _ => None,
        })
    }
    /// The custom warp's eight handles on the bed, in mm; or those of the
    /// shapes being warped.
    pub(super) fn custom_warp_handles(&self) -> Option<Vec<(f64, f64)>> {
        if self.shape_warp.is_some() {
            return self.shape_warp_handles();
        }
        let (source, transform, warp) = self.custom_warp_target()?;
        let affine = transform.affine();
        let handles = warp.handles(source).ok()?;
        Some(
            (handles.into_iter())
                .map(|p| affine * kurbo::Point::new(p.x, p.y))
                .map(|p| (p.x, p.y))
                .collect(),
        )
    }
    /// Moves the dragged custom warp handle to a window position, bending
    /// the preview with it.
    pub(super) fn drag_custom_warp(&mut self, position: (f32, f32)) {
        let Some((index, layout)) = self.text_warp_drag else {
            return;
        };
        let bed = (
            f64::from((position.0 - layout.origin.0) / layout.scale),
            f64::from((position.1 - layout.origin.1) / layout.scale),
        );
        if self.shape_warp.is_some() {
            self.drag_shape_warp(index, bed);
            return;
        }
        let Some((source, transform, warp)) = self.custom_warp_target() else {
            return;
        };
        let at = transform.affine().inverse() * kurbo::Point::from(bed);
        let at = lasercraft::model::Point { x: at.x, y: at.y };
        let Ok(warp) = warp.with_handle_at(source, index, at) else {
            return;
        };
        let preview = warp
            .apply(source)
            .and_then(|outline| outline.world_layout_contours(transform))
            .ok();
        if let Some((current, _)) = &mut self.text_warp {
            *current = warp;
        }
        self.text_warp_preview = preview;
    }
    /// Bends the text into a shape. Preset Shape: a style, a direction and three
    /// percentages, −100 to 100 (typing beyond clamps). Custom (selected text
    /// only): eight envelope handles on the canvas. Confirm stores the warp on
    /// the still-editable text; Release Warp removes it.
    pub(super) fn text_warp_control(
        &self,
        current: Option<Warp>,
        curve: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let button = text_button;
        let apply = |this: &mut Studio, warp: Option<Warp>| {
            this.text_warp = None;
            this.edit_text(|draft| draft.set_warp(warp));
        };
        let toggle = text_button("text-warp", "Warp", self.text_warp.is_some())
            .on_hover(Studio::hint("Bend the text into a preset shape", cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.text_warp.take().is_none() {
                    let warp = current.unwrap_or_default();
                    let fields = [warp.value, warp.horizontal, warp.vertical].map(|value| {
                        cx.new(|cx| {
                            InputState::new(window, cx)
                                .validate(|value, _| accept_native_draft(value))
                                .default_value(value.to_string())
                        })
                    });
                    this.text_warp = Some((warp, fields));
                    this.text_warp_preview = None;
                }
                cx.stop_propagation();
                cx.notify();
            }));
        let Some((warp, fields)) = &self.text_warp else {
            return div().flex().child(toggle);
        };
        let mut styles = div().flex().flex_wrap().gap(px(4.));
        for (index, (style, label)) in WarpStyle::ALL.into_iter().enumerate() {
            let name = format!("text-warp-style-{index}");
            styles = styles.child(
                button(name, label, warp.style == style).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((warp, _)) = &mut this.text_warp {
                            warp.style = style;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        let mut directions = div().flex().gap(px(4.));
        for (direction, label, name) in [
            (
                WarpDirection::Horizontal,
                "Horizontal",
                "text-warp-horizontal",
            ),
            (WarpDirection::Vertical, "Vertical", "text-warp-vertical"),
        ] {
            directions = directions.child(
                button(name.into(), label, warp.direction == direction).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some((warp, _)) = &mut this.text_warp {
                            warp.direction = direction;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        let custom = warp.style == WarpStyle::Custom;
        let mut tabs = div().flex().gap(px(4.)).child(
            button("text-warp-tab-preset".into(), "Preset Shape", !custom).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some((warp, _)) = &mut this.text_warp
                        && warp.style == WarpStyle::Custom
                    {
                        *warp = Warp::default();
                    }
                    cx.stop_propagation();
                    cx.notify();
                },
            )),
        );
        // The envelope's handles are on the selected straight text, not on a
        // draft: a warp straightens a curve, so a curved outline would mislead.
        if !self.text_creation.active && curve == 0. {
            tabs = tabs.child(
                button("text-warp-tab-custom".into(), "Custom", custom).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some((warp, _)) = &mut this.text_warp
                            && warp.style != WarpStyle::Custom
                        {
                            *warp = Warp {
                                style: WarpStyle::Custom,
                                value: 0.,
                                ..Warp::default()
                            };
                            this.text_warp_preview = None;
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                )),
            );
        }
        let mut panel = div()
            .id("text-warp-panel")
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(4.))
            .child(tabs);
        if custom {
            panel = panel.child(tr("Drag the corner and edge handles on the canvas."));
        } else {
            panel = panel.child(div().child(tr("Style")).child(styles)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr("Direction"))
                    .child(directions),
            );
        }
        for ((label, name), field) in [
            ("Warp value %", "text-warp-value"),
            ("Horizontal perspective %", "text-warp-h"),
            ("Vertical perspective %", "text-warp-v"),
        ]
        .into_iter()
        .zip(fields)
        .filter(|_| !custom)
        {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr(label))
                    .child(
                        div()
                            .id(name)
                            .debug_selector(move || name.into())
                            .w(px(70.))
                            .child(stepped_input(
                                format!("{name}-step"),
                                field,
                                NumberStep::number(-100., 100.).live(),
                                cx,
                            )),
                    ),
            );
        }

        let release = current.is_some().then(|| {
            button("text-warp-release".into(), "Release Warp", false).on_click(cx.listener(
                move |this, _, _, cx| {
                    apply(this, None);
                    cx.stop_propagation();
                    cx.notify();
                },
            ))
        });
        let panel =
            panel.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .children(release)
                    .child(button("text-warp-cancel".into(), "Cancel", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.text_warp = None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ))
                    .child(
                        button("text-warp-confirm".into(), "Confirm", true).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some((warp, _)) = &this.text_warp
                                    && warp.style == WarpStyle::Custom
                                {
                                    apply(this, Some(warp.clamped()));
                                } else if let Some((warp, fields)) = &this.text_warp {
                                    let [value, horizontal, vertical] =
                                        fields.each_ref().map(|field| {
                                            decimal(field.read(cx).value().trim())
                                                .parse::<f64>()
                                                .unwrap_or(0.)
                                        });
                                    let warp = Warp {
                                        value,
                                        horizontal,
                                        vertical,
                                        ..*warp
                                    }
                                    .clamped();
                                    apply(this, Some(warp));
                                }
                                cx.stop_propagation();
                                cx.notify();
                            },
                        )),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(div().flex().child(toggle))
            .child(panel)
    }
    /// The text and the path or shape to attach it to, when exactly those
    /// two are selected and the text isn't on a path yet.
    pub(super) fn text_path_pair(&self) -> Option<(u64, u64)> {
        if self.text_creation.active
            || self.scene != Scene::Editor
            || self.composition_blocker().is_some()
        {
            return None;
        }
        let [
            SelectionTarget::Shape { id: a },
            SelectionTarget::Shape { id: b },
        ] = self.selection.observed.targets.as_slice()
        else {
            return None;
        };
        let shape = |id: &u64| self.document.shapes.iter().find(|s| s.id() == *id);
        match (shape(a)?, shape(b)?) {
            (text @ Shape::Text { spec, .. }, path) | (path, text @ Shape::Text { spec, .. })
                if spec.path.is_none()
                    && !matches!(path, Shape::Text { .. } | Shape::Bitmap { .. }) =>
            {
                Some((text.id(), path.id()))
            }
            _ => None,
        }
    }
    pub(super) fn text_detach_enabled(&self) -> bool {
        self.text_conversion_enabled()
            && self
                .selected_standalone_text()
                .is_some_and(|spec| spec.path.is_some())
    }
    /// Studio's "Attach text to path" and "Detach text from path".
    pub(super) fn attach_selected_text(&mut self, attach: bool) {
        let epoch = self.selection.observed.epoch;
        if attach {
            let Some((id, path_id)) = self.text_path_pair() else {
                self.message = Notice::info("Select one text and one path or shape first");
                return;
            };
            self.dispatch_selection(
                "attach_text_to_path",
                json!({"id": id, "path_id": path_id, "expected_selection_epoch": epoch}),
                Transition::Composed,
            );
        } else if self.text_detach_enabled() {
            self.dispatch_selection(
                "detach_text_from_path",
                json!({"id": self.selected, "expected_selection_epoch": epoch}),
                Transition::Composed,
            );
        } else {
            self.message = Notice::info("Select one text on a path first");
            return;
        }
        if self.message.is_empty() {
            self.message = if attach {
                Notice::done("Text attached to the path")
            } else {
                Notice::done("Text detached from its path")
            };
        }
    }
    pub(super) fn text_style_list(
        &self,
        family: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut choices = div()
            .id("text-style-list")
            .max_h(px(160.))
            .overflow_y_scroll()
            .border_1()
            .border_color(rgb(palette().border));
        for (index, choice) in self.text_fonts().iter().enumerate() {
            if Some(choice.family.as_str()) != family {
                continue;
            }
            choices = choices.child(
                div()
                    .id(SharedString::from(format!("text-style-{index}")))
                    .px(px(8.))
                    .py(px(5.))
                    .cursor_pointer()
                    .child(text_creation_ui::font_row_label(self.text_fonts(), index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick_text_font(index);
                        this.text_panel.close(TextDrawer::Styles);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        choices
    }
    pub(super) fn text_font_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div()
            .id("text-font-list")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll();
        let fonts = self.text_fonts();
        let current = self.text_font_index().and_then(|index| fonts.get(index));
        let used: Vec<String> = self
            .document
            .shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text { spec, .. } => Some(spec.font.family.clone()),
                _ => None,
            })
            .collect();
        let sections = text_creation_ui::drawer_sections(
            fonts,
            &self.text_panel.font_search,
            &self.favorite_fonts,
            &used,
        );
        let headed = sections.len() > 1;
        for (heading, rows) in sections {
            if headed {
                list = list.child(
                    div()
                        .px(px(12.))
                        .pt(px(8.))
                        .pb(px(2.))
                        .text_color(rgb(palette().text_muted))
                        .child(tr(heading)),
                );
            }
            for index in rows {
                let family = fonts[index].family.clone();
                let chosen = current.is_some_and(|font| font.family == family);
                let starred = self.favorite_fonts.contains(&family);
                list = list.child(
                    div()
                        .id(SharedString::from(format!("text-font-{index}")))
                        .debug_selector(move || format!("text-font-{index}"))
                        .px(px(12.))
                        .py(px(5.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(chosen, |row| row.bg(rgb(palette().accent_soft)))
                        .child(if chosen { "✓" } else { " " })
                        .child(
                            div()
                                .flex_1()
                                .font_family(family.clone())
                                .text_size(px(15.))
                                .child(family.clone()),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("text-font-star-{index}")))
                                .debug_selector(move || format!("text-font-star-{index}"))
                                .px(px(4.))
                                .text_color(rgb(if starred {
                                    0xe0a100
                                } else {
                                    palette().text_faint
                                }))
                                .child(if starred { "★" } else { "☆" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_preference(
                                        "set_font_favorite",
                                        json!({"family":family,"favorite":!starred}),
                                        if starred {
                                            "Removed from favourite fonts"
                                        } else {
                                            "Added to favourite fonts"
                                        },
                                        cx,
                                    );
                                    cx.stop_propagation();
                                })),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            // Keep the chosen style when its family is picked again.
                            let fonts = this.text_fonts();
                            let current = this.text_font_index();
                            let family = |index: usize| fonts.get(index).map(|font| &font.family);
                            let same = current.is_some_and(|i| family(i) == family(index));
                            this.pick_text_font(current.filter(|_| same).unwrap_or(index));
                            this.text_panel.close(TextDrawer::Fonts);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                );
            }
        }
        div()
            .absolute()
            .top(px(self.topbar_height()))
            .bottom(px(0.))
            .left(px(52.))
            .w(px(300.))
            .bg(rgb(palette().panel))
            .border_r_1()
            .border_color(rgb(palette().border))
            .flex()
            .flex_col()
            .id("text-font-drawer")
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(48.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tr("Fonts"))
                    .child(
                        div()
                            .id("text-font-close")
                            .cursor_pointer()
                            .child("✕")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.text_panel.close(TextDrawer::Fonts);
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .px(px(12.))
                    .text_color(rgb(palette().text_muted))
                    .child(tr("Local Fonts")),
            )
            .child(
                div()
                    .id("text-font-search-row")
                    .debug_selector(|| "text-font-search-row".into())
                    .mx(px(12.))
                    .my(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(5.))
                    .child(Input::new(
                        self.text_font_search_input
                            .as_ref()
                            .expect("font search input"),
                    )),
            )
            .child(list)
    }
}
