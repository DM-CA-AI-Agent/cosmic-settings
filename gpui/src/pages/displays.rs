//! Displays: how they're arranged, and each one's mode, scale and rotation.
//! Read and changed through the `cosmic-randr` command, as upstream does.

mod arrange;

use std::collections::BTreeMap;
use std::time::Duration;

use cosmic_gpui::{Button, ButtonKind, CosmicTheme, rgba};
use cosmic_randr_shell::{
    AdaptiveSyncAvailability, AdaptiveSyncState, List, Mode, Output, Transform,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, Context, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Render,
    Task, Window, div, px,
};

use crate::ui::{self, Dropdown};
use arrange::Rect;

const SCALES: [u32; 11] = [50, 75, 100, 125, 150, 175, 200, 225, 250, 275, 300];
/// How long a change that might leave the screen unusable waits to be kept.
const CONFIRM_SECONDS: u32 = 10;
/// The arrangement's drawing area.
const AREA: (f32, f32) = (620.0, 240.0);

/// One change to one display.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    Position(i32, i32),
    Mode(u32, u32, u32),
    Sync(AdaptiveSyncState),
    Scale(u32),
    Transform(Transform),
    Enabled(bool),
}

fn refresh(rate: u32) -> String {
    format!("{}.{:03}", rate / 1000, rate % 1000)
}

fn current<'a>(list: &'a List, output: &Output) -> Option<&'a Mode> {
    output.current.and_then(|key| list.modes.get(key))
}

/// The `cosmic-randr` arguments that make `request` of `output`.
fn arguments(list: &List, output: &Output, request: Request) -> Option<Vec<String>> {
    if let Request::Enabled(on) = request {
        let verb = if on { "enable" } else { "disable" };
        return Some(vec![verb.into(), output.name.clone()]);
    }
    let mut args = vec!["mode".to_string()];
    let mode = current(list, output);
    let (width, height, rate) = match request {
        Request::Mode(width, height, rate) => (width, height, rate),
        _ => {
            let mode = mode?;
            (mode.size.0, mode.size.1, mode.refresh_rate)
        }
    };
    match request {
        // Joined with `=` so a negative number isn't read as another option.
        Request::Position(x, y) => args.extend([format!("--pos-x={x}"), format!("--pos-y={y}")]),
        Request::Sync(state) => args.extend([
            "--adaptive-sync".into(),
            <&'static str>::from(state).to_string(),
        ]),
        Request::Scale(scale) => args.extend([
            "--scale".into(),
            format!("{}.{:02}", scale / 100, scale % 100),
        ]),
        Request::Transform(transform) => {
            args.extend(["--transform".into(), transform.to_string()]);
        }
        Request::Mode(..) | Request::Enabled(_) => {}
    }
    args.extend([
        "--refresh".into(),
        refresh(rate),
        output.name.clone(),
        width.to_string(),
        height.to_string(),
    ]);
    Some(args)
}

/// What would undo `request`.
fn undo(list: &List, output: &Output, request: Request) -> Option<Request> {
    Some(match request {
        Request::Position(..) => Request::Position(output.position.0, output.position.1),
        Request::Mode(..) => {
            let mode = current(list, output)?;
            Request::Mode(mode.size.0, mode.size.1, mode.refresh_rate)
        }
        Request::Sync(_) => Request::Sync(output.adaptive_sync?),
        Request::Scale(_) => Request::Scale((output.scale * 100.0).round() as u32),
        Request::Transform(_) => Request::Transform(output.transform?),
        Request::Enabled(_) => Request::Enabled(output.enabled),
    })
}

/// The resolutions of a display, largest first, each with its refresh rates.
fn modes(list: &List, output: &Output) -> Vec<((u32, u32), Vec<u32>)> {
    let mut modes: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
    for mode in output.modes.iter().filter_map(|&key| list.modes.get(key)) {
        modes.entry(mode.size).or_default().push(mode.refresh_rate);
    }
    modes
        .into_iter()
        .rev()
        .map(|(size, mut rates)| {
            rates.sort_unstable_by(|a, b| b.cmp(a));
            rates.dedup();
            (size, rates)
        })
        .collect()
}

/// The space a display takes on the desktop.
fn area(list: &List, output: &Output) -> Option<Rect> {
    let mode = current(list, output)?;
    let scale = output.scale.max(0.1);
    let (mut width, mut height) = (mode.size.0 as f64 / scale, mode.size.1 as f64 / scale);
    if matches!(
        output.transform,
        Some(
            Transform::Rotate90
                | Transform::Rotate270
                | Transform::Flipped90
                | Transform::Flipped270
        )
    ) {
        std::mem::swap(&mut width, &mut height);
    }
    Some(Rect {
        x: output.position.0,
        y: output.position.1,
        width: width.round() as i32,
        height: height.round() as i32,
    })
}

fn display_name(output: &Output) -> String {
    let (w, h) = output.physical;
    let inches = ((w as f32).powi(2) + (h as f32).powi(2)).sqrt() * 0.039_370_1;
    let size = format!("{inches:.1}\"");
    let built_in = ["eDP-", "LVDS-", "DSI-"]
        .iter()
        .any(|prefix| output.name.starts_with(prefix));
    if built_in {
        fl!("display", "laptop", size = size)
    } else {
        fl!(
            "display",
            "external",
            size = size,
            output = output.name.as_str()
        )
    }
}

/// A change waiting to be kept, and how to take it back.
struct Unconfirmed {
    name: String,
    undo: Request,
    seconds: u32,
    _countdown: Task<()>,
}

/// A display being dragged in the arrangement.
struct Drag {
    name: String,
    start: gpui::Point<Pixels>,
    from: Rect,
    now: Rect,
}

pub struct Displays {
    runtime: tokio::runtime::Handle,
    list: List,
    selected: String,
    unconfirmed: Option<Unconfirmed>,
    drag: Option<Drag>,
    /// Desktop pixels per drawn pixel, fixed while dragging.
    zoom: f32,
    failed: Option<String>,
    _watch: Task<()>,
}

async fn list(runtime: &tokio::runtime::Handle) -> Result<List, String> {
    // The listing blocks while the command runs.
    runtime
        .spawn_blocking(|| futures::executor::block_on(cosmic_randr_shell::list()))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

impl Displays {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let handle = runtime.clone();
        // Displays come and go, so look again every so often while open.
        let watch = cx.spawn(async move |this, cx| {
            loop {
                let found = list(&handle).await;
                if this.update(cx, |this, cx| this.show(found, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        });
        Self {
            runtime,
            list: List::default(),
            selected: String::new(),
            unconfirmed: None,
            drag: None,
            zoom: 10.0,
            failed: None,
            _watch: watch,
        }
    }

    fn show(&mut self, found: Result<List, String>, cx: &mut Context<Self>) {
        match found {
            Ok(list) => {
                self.list = list;
                if self.output(&self.selected).is_none() {
                    self.selected = self.names().into_iter().next().unwrap_or_default();
                }
            }
            Err(error) => {
                tracing::error!(error, "failed to list the displays");
                self.failed = Some(error);
            }
        }
        cx.notify();
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.list.outputs.values().map(|o| o.name.clone()).collect();
        names.sort();
        names
    }

    fn output(&self, name: &str) -> Option<&Output> {
        self.list.outputs.values().find(|o| o.name == name)
    }

    /// Runs `cosmic-randr` for each set of arguments in turn, then looks again.
    fn run(&mut self, commands: Vec<Vec<String>>, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let task = self.runtime.spawn(async move {
            for args in commands {
                let status = tokio::process::Command::new("cosmic-randr")
                    .args(&args)
                    .status()
                    .await
                    .map_err(|error| error.to_string())?;
                if !status.success() {
                    return Err(format!("cosmic-randr {}: {status}", args.join(" ")));
                }
            }
            Ok(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string()).flatten();
            let found = list(&runtime).await;
            let _ = this.update(cx, |this, cx| {
                this.failed = result.err();
                this.show(found, cx);
            });
        })
        .detach();
    }

    /// Changes the selected display, asking to keep the change if it could
    /// leave the screen unusable.
    fn request(&mut self, request: Request, confirm: bool, cx: &mut Context<Self>) {
        let Some(output) = self.output(&self.selected) else {
            return;
        };
        let Some(args) = arguments(&self.list, output, request) else {
            return;
        };
        let name = output.name.clone();
        // A second change keeps the way back to where things were before both.
        let undo = match &self.unconfirmed {
            Some(waiting) if waiting.name == name && same_kind(waiting.undo, request) => {
                Some(waiting.undo)
            }
            _ => undo(&self.list, output, request),
        };
        self.unconfirmed = None;
        if let Some(undo) = undo.filter(|undo| confirm && *undo != request) {
            let countdown = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let done = this.update(cx, |this, cx| this.tick(cx));
                    if done.unwrap_or(true) {
                        return;
                    }
                }
            });
            self.unconfirmed = Some(Unconfirmed {
                name,
                undo,
                seconds: CONFIRM_SECONDS,
                _countdown: countdown,
            });
        }
        self.run(vec![args], cx);
    }

    /// Counts a second off. True once nothing is waiting.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(waiting) = &mut self.unconfirmed else {
            return true;
        };
        waiting.seconds = waiting.seconds.saturating_sub(1);
        cx.notify();
        if waiting.seconds == 0 {
            self.revert(cx);
            return true;
        }
        false
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        let Some(waiting) = self.unconfirmed.take() else {
            return;
        };
        if let Some(output) = self.output(&waiting.name)
            && let Some(args) = arguments(&self.list, output, waiting.undo)
        {
            self.run(vec![args], cx);
        }
    }

    fn mirror(&mut self, args: [&str; 3], cx: &mut Context<Self>) {
        self.run(vec![args.map(String::from).to_vec()], cx);
    }

    /// Moves a display to where it was dropped, beside the others.
    fn drop_display(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        cx.notify();
        if drag.now == drag.from {
            return;
        }
        let others: Vec<Rect> = self
            .list
            .outputs
            .values()
            .filter(|o| o.enabled && o.mirroring.is_none() && o.name != drag.name)
            .filter_map(|o| area(&self.list, o))
            .collect();
        let dropped = arrange::snap(drag.now, &others);
        // Only the moved display is placed: cosmic-randr shifts everything so
        // the layout starts at zero again, and a second command would be
        // against positions that had already moved.
        let command = self.output(&drag.name).and_then(|output| {
            arguments(&self.list, output, Request::Position(dropped.x, dropped.y))
        });
        if let Some(command) = command {
            self.run(vec![command], cx);
        }
    }

    fn arrangement(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let shown: Vec<(String, Rect)> = self
            .names()
            .into_iter()
            .filter_map(|name| {
                let output = self.output(&name)?;
                if !output.enabled || output.mirroring.is_some() {
                    return None;
                }
                let rect = area(&self.list, output)?;
                Some((name, rect))
            })
            .collect();
        let (left, top) = arrange::origin(shown.iter().map(|(_, rect)| *rect));
        let right = shown.iter().map(|(_, r)| r.x + r.width).max().unwrap_or(0);
        let bottom = shown.iter().map(|(_, r)| r.y + r.height).max().unwrap_or(0);
        // Room to drag a display around the others.
        if self.drag.is_none() {
            self.zoom = (((right - left) as f32 / (AREA.0 * 0.6))
                .max((bottom - top) as f32 / (AREA.1 * 0.6)))
            .max(1.0);
        }
        let zoom = self.zoom;
        let offset = (
            (AREA.0 - (right - left) as f32 / zoom) / 2.0,
            (AREA.1 - (bottom - top) as f32 / zoom) / 2.0,
        );
        let theme = CosmicTheme::get(cx);
        let accent = rgba(theme.accent_color());
        let fill = rgba(theme.background(false).divider);
        let text = rgba(theme.background(false).on);

        let mut stage = div()
            .id("arrangement")
            .relative()
            .h(px(AREA.1))
            .w(px(AREA.0))
            .overflow_hidden()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    this.drop_display(cx);
                    return;
                }
                let zoom = this.zoom;
                if let Some(drag) = &mut this.drag {
                    let moved = event.position - drag.start;
                    drag.now = Rect {
                        x: drag.from.x + (f32::from(moved.x) * zoom) as i32,
                        y: drag.from.y + (f32::from(moved.y) * zoom) as i32,
                        ..drag.from
                    };
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.drop_display(cx)),
            );
        for (index, (name, rect)) in shown.into_iter().enumerate() {
            let at = match &self.drag {
                Some(drag) if drag.name == name => drag.now,
                _ => rect,
            };
            let selected = name == self.selected;
            let pressed = name.clone();
            stage = stage.child(
                div()
                    .id(("display", index))
                    .absolute()
                    .left(px(offset.0 + (at.x - left) as f32 / zoom))
                    .top(px(offset.1 + (at.y - top) as f32 / zoom))
                    .w(px(rect.width as f32 / zoom))
                    .h(px(rect.height as f32 / zoom))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(fill)
                    .border_2()
                    .border_color(if selected { accent } else { text })
                    .text_color(text)
                    .cursor_grab()
                    .child(name)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.selected = pressed.clone();
                            this.drag = Some(Drag {
                                name: pressed.clone(),
                                start: event.position,
                                from: rect,
                                now: rect,
                            });
                            cx.notify();
                        }),
                    ),
            );
        }
        let hint = cosmic_gpui::caption(fl!("display", "arrangement-desc")).into_any_element();
        ui::section(
            Some(fl!("display", "arrangement")),
            [hint, stage.into_any_element()],
            cx,
        )
    }

    fn options(&self, output: &Output, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        let name = output.name.clone();
        let others: Vec<String> = self
            .names()
            .into_iter()
            .filter(|other| *other != name)
            .collect();
        let enabled_count = self.list.outputs.values().filter(|o| o.enabled).count();
        // The only working display can't be turned off.
        if !output.enabled || enabled_count > 1 {
            rows.push(ui::toggle(
                "enable",
                fl!("display", "enable"),
                None,
                output.enabled,
                cx.listener(|this, on: &bool, _, cx| {
                    this.request(Request::Enabled(*on), true, cx);
                }),
                cx,
            ));
        }
        if !others.is_empty() {
            let selected = match &output.mirroring {
                None => Some(0),
                Some(from) => others.iter().position(|o| o == from).map(|i| i + 1),
            };
            let labels = std::iter::once(fl!("mirroring", "dont"))
                .chain(
                    others
                        .iter()
                        .map(|o| fl!("mirroring", "mirror", display = o.as_str())),
                )
                .collect();
            let mirrored = name.clone();
            let dropdown = Dropdown::new(
                "mirroring",
                labels,
                selected,
                cx.listener(
                    move |this, index: &usize, _, cx| match index.checked_sub(1) {
                        None => this.request(Request::Enabled(true), false, cx),
                        Some(from) => this.mirror(["mirror", &mirrored, &others[from]], cx),
                    },
                ),
            );
            rows.push(ui::row(fl!("mirroring"), None, dropdown));
        }
        if !output.enabled || output.mirroring.is_some() {
            return rows;
        }

        let modes = modes(&self.list, output);
        if let Some(mode) = current(&self.list, output) {
            let resolutions = modes.iter().map(|((w, h), _)| format!("{w}x{h}")).collect();
            let at = modes.iter().position(|(size, _)| *size == mode.size);
            let choices = modes.clone();
            let resolution = Dropdown::new(
                "resolution",
                resolutions,
                at,
                cx.listener(move |this, index: &usize, _, cx| {
                    let ((w, h), rates) = &choices[*index];
                    this.request(Request::Mode(*w, *h, rates[0]), true, cx);
                }),
            );
            rows.push(ui::row(fl!("display", "resolution"), None, resolution));
            if let Some(at) = at {
                let (size, rates) = modes[at].clone();
                let selected = rates.iter().position(|rate| *rate == mode.refresh_rate);
                let labels = rates
                    .iter()
                    .map(|rate| format!("{:.2} Hz", *rate as f64 / 1000.0))
                    .collect();
                let rate = Dropdown::new(
                    "refresh",
                    labels,
                    selected,
                    cx.listener(move |this, index: &usize, _, cx| {
                        this.request(Request::Mode(size.0, size.1, rates[*index]), true, cx);
                    }),
                );
                rows.push(ui::row(fl!("display", "refresh-rate"), None, rate));
            }
        }

        if let Some(state) = output.adaptive_sync {
            let choices: &[(AdaptiveSyncState, &str)] = match output.adaptive_sync_availability {
                Some(AdaptiveSyncAvailability::Supported) => &[
                    (AdaptiveSyncState::Always, "force"),
                    (AdaptiveSyncState::Auto, "auto"),
                    (AdaptiveSyncState::Disabled, "disabled"),
                ],
                Some(AdaptiveSyncAvailability::RequiresModeset) => &[
                    (AdaptiveSyncState::Always, "enabled"),
                    (AdaptiveSyncState::Disabled, "disabled"),
                ],
                _ => &[],
            };
            if !choices.is_empty() {
                let labels = choices
                    .iter()
                    .map(|(_, key)| match *key {
                        "force" => fl!("vrr", "force"),
                        "auto" => fl!("vrr", "auto"),
                        "enabled" => fl!("vrr", "enabled"),
                        _ => fl!("vrr", "disabled"),
                    })
                    .collect();
                let selected = choices.iter().position(|(s, _)| *s == state);
                let vrr = Dropdown::new(
                    "vrr",
                    labels,
                    selected,
                    cx.listener(move |this, index: &usize, _, cx| {
                        this.request(Request::Sync(choices[*index].0), true, cx);
                    }),
                );
                rows.push(ui::row(fl!("vrr"), None, vrr));
            }
        }

        // The list's steps of 25%, then the extra few percent separately.
        let scale = (output.scale * 100.0).round() as u32;
        let base = SCALES
            .iter()
            .rev()
            .copied()
            .find(|step| *step <= scale)
            .unwrap_or(SCALES[0]);
        let extra = (scale.saturating_sub(base) / 5 * 5).min(20);
        let scales = Dropdown::new(
            "scale",
            SCALES.iter().map(|s| format!("{s}%")).collect(),
            SCALES.iter().position(|s| *s == base),
            cx.listener(move |this, index: &usize, _, cx| {
                this.request(Request::Scale(SCALES[*index] + extra), false, cx);
            }),
        );
        rows.push(ui::row(fl!("display", "scale"), None, scales));
        let extras = Dropdown::new(
            "extra-scale",
            (0..5).map(|step| format!("+{}%", step * 5)).collect(),
            Some((extra / 5) as usize),
            cx.listener(move |this, index: &usize, _, cx| {
                this.request(Request::Scale(base + *index as u32 * 5), false, cx);
            }),
        );
        rows.push(ui::row(
            fl!("display", "additional-scale-options"),
            None,
            extras,
        ));

        let transforms = [
            Transform::Normal,
            Transform::Rotate90,
            Transform::Rotate180,
            Transform::Rotate270,
        ];
        let orientation = Dropdown::new(
            "orientation",
            vec![
                fl!("orientation", "standard"),
                fl!("orientation", "rotate-90"),
                fl!("orientation", "rotate-180"),
                fl!("orientation", "rotate-270"),
            ],
            transforms.iter().position(|t| output.transform == Some(*t)),
            cx.listener(move |this, index: &usize, _, cx| {
                this.request(Request::Transform(transforms[*index]), true, cx);
            }),
        );
        rows.push(ui::row(fl!("orientation"), None, orientation));
        rows
    }

    fn confirmation(&self, seconds: u32, cx: &mut Context<Self>) -> AnyElement {
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(
                Button::new("revert", fl!("dialog", "revert-settings"))
                    .kind(ButtonKind::Standard)
                    .on_click(cx.listener(|this, _, _, cx| this.revert(cx))),
            )
            .child(
                Button::new("keep", fl!("dialog", "keep-changes"))
                    .kind(ButtonKind::Suggested)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.unconfirmed = None;
                        cx.notify();
                    })),
            );
        let prompt = cosmic_gpui::body(fl!("dialog", "change-prompt", time = seconds));
        ui::section(
            Some(fl!("dialog", "title")),
            [prompt.into_any_element(), buttons.into_any_element()],
            cx,
        )
    }
}

fn same_kind(a: Request, b: Request) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}

impl Render for Displays {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(24.0));
        if let Some(waiting) = &self.unconfirmed {
            let seconds = waiting.seconds;
            page = page.child(self.confirmation(seconds, cx));
        }
        if let Some(error) = &self.failed {
            page = page.child(cosmic_gpui::body(error.clone()));
        }
        let names = self.names();
        let placed = self
            .list
            .outputs
            .values()
            .filter(|o| o.enabled && o.mirroring.is_none())
            .count();
        // There's nothing to arrange with only one screen in the layout.
        if placed > 1 {
            page = page.child(self.arrangement(cx));
        }
        if names.len() > 1 {
            let mut tabs = div().flex().flex_wrap().gap(px(8.0));
            for (index, name) in names.into_iter().enumerate() {
                let Some(output) = self.output(&name) else {
                    continue;
                };
                tabs = tabs.child(
                    Button::new(("tab", index), display_name(output))
                        .kind(ButtonKind::Standard)
                        .selected(name == self.selected)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = name.clone();
                            cx.notify();
                        })),
                );
            }
            page = page.child(tabs);
        }
        if let Some(output) = self.output(&self.selected).cloned() {
            let title = display_name(&output);
            let rows = self.options(&output, cx);
            page = page.child(ui::section(Some(title), rows, cx));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> (List, Output) {
        let mut list = List::default();
        let small = list.modes.insert(Mode {
            size: (1280, 720),
            refresh_rate: 60_000,
            preferred: false,
        });
        let big = list.modes.insert(Mode {
            size: (1920, 1080),
            refresh_rate: 59_940,
            preferred: true,
        });
        let mut output = Output::new();
        output.name = "DP-1".into();
        output.enabled = true;
        output.scale = 1.5;
        output.position = (100, 0);
        output.transform = Some(Transform::Rotate90);
        output.modes = vec![small, big];
        output.current = Some(big);
        (list, output)
    }

    #[test]
    fn commands_carry_the_current_mode() {
        let (list, output) = list();
        let args = |request| arguments(&list, &output, request).unwrap().join(" ");
        assert_eq!(
            args(Request::Scale(125)),
            "mode --scale 1.25 --refresh 59.940 DP-1 1920 1080"
        );
        assert_eq!(
            args(Request::Mode(1280, 720, 60_000)),
            "mode --refresh 60.000 DP-1 1280 720"
        );
        assert_eq!(args(Request::Enabled(false)), "disable DP-1");
        assert_eq!(
            args(Request::Position(-1920, 0)),
            "mode --pos-x=-1920 --pos-y=0 --refresh 59.940 DP-1 1920 1080"
        );
    }

    #[test]
    fn undo_goes_back_to_what_is_shown() {
        let (list, output) = list();
        assert_eq!(
            undo(&list, &output, Request::Mode(1280, 720, 60_000)),
            Some(Request::Mode(1920, 1080, 59_940))
        );
        assert_eq!(
            undo(&list, &output, Request::Scale(100)),
            Some(Request::Scale(150))
        );
    }

    #[test]
    fn a_rotated_scaled_display_takes_less_width_than_height() {
        let (list, output) = list();
        assert_eq!(
            area(&list, &output),
            Some(Rect {
                x: 100,
                y: 0,
                width: 720,
                height: 1280
            })
        );
        assert_eq!(modes(&list, &output)[0].0, (1920, 1080));
    }
}
