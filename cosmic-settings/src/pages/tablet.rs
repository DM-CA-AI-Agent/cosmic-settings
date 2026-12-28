//! Drawing tablets: whether each is used, and the display it draws on.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use cosmic_comp_config::input::{DeviceState, InputConfig};
use gpui::prelude::*;
use gpui::{AnyElement, AppContext, Context, IntoElement, Render, Task, Window, div, px};

use crate::ui::{self, Dropdown};

const KEY: &str = "input_devices";

/// What one input node of a device says about itself.
struct Node {
    /// The same for every node of one physical device.
    device: String,
    name: String,
    /// The part that takes the pen, not its buttons or a touch surface.
    pen: bool,
}

/// The name each tablet's pen goes by, which its settings are stored under.
fn pens(nodes: impl IntoIterator<Item = Node>) -> Vec<String> {
    let mut by_device = BTreeMap::new();
    for node in nodes {
        if node.pen {
            by_device
                .entry(node.device)
                .or_insert_with(|| node.name.trim_matches('"').to_owned());
        }
    }
    by_device.into_values().collect()
}

fn group(device: &udev::Device) -> String {
    if let Some(group) = device.property_value("LIBINPUT_DEVICE_GROUP") {
        return group.to_string_lossy().into_owned();
    }
    let mut current = Some(device.clone());
    while let Some(candidate) = current {
        if candidate.devtype().is_some_and(|t| t == "usb_device") {
            return candidate.syspath().to_string_lossy().into_owned();
        }
        current = candidate.parent();
    }
    device.syspath().to_string_lossy().into_owned()
}

fn connected() -> std::io::Result<Vec<String>> {
    let mut scanner = udev::Enumerator::new()?;
    scanner.match_subsystem("input")?;
    let nodes = scanner.scan_devices()?.filter_map(|device| {
        let is = |property| device.property_value(property).is_some_and(|v| v == "1");
        if !is("ID_INPUT_TABLET") {
            return None;
        }
        Some(Node {
            name: device
                .property_value("NAME")?
                .to_string_lossy()
                .into_owned(),
            pen: !is("ID_INPUT_TABLET_PAD") && !is("ID_INPUT_TOUCHPAD"),
            device: group(&device),
        })
    });
    Ok(pens(nodes))
}

/// "Not set", then the connected displays, then the saved one if it's away.
fn output_choices(
    not_set: String,
    displays: &[String],
    saved: Option<&str>,
) -> (Vec<String>, usize) {
    let mut names = vec![not_set];
    names.extend(displays.iter().cloned());
    if let Some(saved) = saved
        && !displays.iter().any(|name| name == saved)
    {
        names.push(saved.to_owned());
    }
    let selected = saved
        .and_then(|saved| names.iter().skip(1).position(|name| name == saved))
        .map_or(0, |index| index + 1);
    (names, selected)
}

pub struct Tablet {
    comp: Option<cosmic_config::Config>,
    saved: HashMap<String, InputConfig>,
    tablets: Vec<String>,
    displays: Vec<String>,
    _refresh: Task<()>,
}

impl Tablet {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let comp = super::config("com.system76.CosmicComp");
        let saved = super::read(comp.as_ref(), KEY, HashMap::new());
        // Tablets and displays are plugged and unplugged while the page is open.
        let refresh = cx.spawn(async move |this, cx| {
            loop {
                let tablets = cx.background_spawn(async { connected() }).await;
                let listed = runtime.spawn(cosmic_randr_shell::list()).await;
                let updated = this.update(cx, |this, cx| {
                    match tablets {
                        Ok(tablets) => this.tablets = tablets,
                        Err(error) => tracing::warn!(%error, "failed to list tablets"),
                    }
                    if let Ok(Ok(list)) = listed {
                        this.displays = list.outputs.values().map(|o| o.name.clone()).collect();
                        this.displays.sort();
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        });
        Self {
            comp,
            saved,
            tablets: Vec::new(),
            displays: Vec::new(),
            _refresh: refresh,
        }
    }

    /// Changes one device's settings, on top of what is stored now so that
    /// other devices keep theirs.
    fn change(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut InputConfig),
        cx: &mut Context<Self>,
    ) {
        let mut saved: HashMap<String, InputConfig> =
            super::read(self.comp.as_ref(), KEY, HashMap::new());
        change(saved.entry(name.to_owned()).or_default());
        super::write(self.comp.as_ref(), KEY, saved.clone());
        self.saved = saved;
        cx.notify();
    }

    fn rows(&self, index: usize, name: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let config = self.saved.get(name);
        let enabled = config.is_none_or(|c| c.state != DeviceState::Disabled);
        let device = name.to_owned();
        let switch = cosmic_gpui::switch(("tablet-enabled", index), enabled, cx).on_click(
            cx.listener(move |this, _, _, cx| {
                let state = if enabled {
                    DeviceState::Disabled
                } else {
                    DeviceState::Enabled
                };
                this.change(&device, |config| config.state = state, cx);
            }),
        );
        let mut rows = vec![ui::row(fl!("drawing-tablet", "enabled"), None, switch)];
        if enabled {
            let saved = config.and_then(|c| c.map_to_output.as_deref());
            let (names, selected) =
                output_choices(fl!("drawing-tablet", "not-set"), &self.displays, saved);
            let device = name.to_owned();
            let choices = names.clone();
            let dropdown = Dropdown::new(
                format!("tablet-output-{index}"),
                names,
                Some(selected),
                cx.listener(move |this, picked: &usize, _, cx| {
                    let output = choices.get(*picked).filter(|_| *picked > 0).cloned();
                    this.change(&device, |config| config.map_to_output = output, cx);
                }),
            );
            rows.push(ui::row(
                fl!("drawing-tablet", "map-to-display"),
                None,
                dropdown,
            ));
        }
        rows
    }
}

impl Render for Tablet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(24.0));
        if self.tablets.is_empty() {
            let none = ui::value(fl!("drawing-tablet", "no-devices-detected")).into_any_element();
            return page.child(ui::section(None, [none], cx));
        }
        for (index, name) in self.tablets.clone().into_iter().enumerate() {
            let rows = self.rows(index, &name, cx);
            page = page.child(ui::section(Some(name), rows, cx));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(device: &str, name: &str, pen: bool) -> Node {
        Node {
            device: device.into(),
            name: name.into(),
            pen,
        }
    }

    #[test]
    fn each_tablet_is_listed_once_by_its_pen() {
        let found = pens([
            node("a", "\"Wacom Pad\"", false),
            node("a", "\"Wacom Pen\"", true),
            node("a", "\"Wacom Eraser\"", true),
            node("b", "Huion Pen", true),
            node("c", "Touch", false),
        ]);
        assert_eq!(found, ["Wacom Pen", "Huion Pen"]);
    }

    #[test]
    fn a_saved_display_stays_chosen_while_it_is_away() {
        let displays = ["DP-1".to_string()];
        let (names, selected) = output_choices("Not set".into(), &displays, Some("HDMI-1"));
        assert_eq!(names, ["Not set", "DP-1", "HDMI-1"]);
        assert_eq!(selected, 2);
        assert_eq!(
            output_choices("Not set".into(), &displays, Some("DP-1")).1,
            1
        );
        assert_eq!(output_choices("Not set".into(), &displays, None).1, 0);
    }
}
