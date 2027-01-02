//! The macOS menu bar: the app's own actions, with the shortcuts Mac apps use, beside the system's
//! window and app items. Every label is in the app's language, and follows it when it changes.
//!
//! The Edit items are the app's own too: the system's send their selectors to the window, which
//! doesn't answer them (egui's text boxes take keys and egui events), so they'd stay greyed out.

use crate::CraftApp;
use crate::i18n::tr;
use crate::palette::{self, AppCommand};
use crate::state::Screen;
use craft_anything_engine::Mode;
use craft_menu::{Builtin, Chord, CommandRef, Event, Gate, Item, ItemRole, Layout, LayoutOptions, Menu, MenuRole, ModalRules, NativeMenu, Node};
use craft_ui::runtime::egui::input_filter as craft_menu_input;

const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const NEW_ISSUE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new/choose");

#[derive(Debug, Clone, Copy)]
enum Action {
    App(AppCommand),
    NewProject,
    Palette,
    Mode(Mode),
    Deep(bool),
    Quit,
    Minimize,
    About,
    Fullscreen,
    Updates,
    Url(&'static str),
    Edit(Edit),
}

/// An Edit item, done by the text box being typed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// Shared menu model and the app's deferred commands. Craft Anything owns its text/image
/// clipboard handling, not the native backend or platform menu tree.
pub struct MenuBar {
    driver: NativeMenu,
    raw_menu_input: craft_menu_input::NativeMenuInput,
    pending: Vec<Action>,
    about: bool,
}

const EDIT_COMMANDS: &[(&str, &str, &str, Edit)] = &[
    ("edit.undo", "Undo", "Cmd+Z", Edit::Undo),
    ("edit.redo", "Redo", "Cmd+Shift+Z", Edit::Redo),
    ("edit.cut", "Cut", "Cmd+X", Edit::Cut),
    ("edit.copy", "Copy", "Cmd+C", Edit::Copy),
    ("edit.paste", "Paste", "Cmd+V", Edit::Paste),
    ("edit.select-all", "Select all", "Cmd+A", Edit::SelectAll),
];

impl Action {
    fn from_command(command: &CommandRef) -> Option<Self> {
        if let Some(builtin) = Builtin::of(command) {
            return match builtin {
                Builtin::Quit => Some(Self::Quit),
                Builtin::Minimize => Some(Self::Minimize),
                // Hide, Services and the standard window items run in the platform backend.
                _ => None,
            };
        }
        Some(match command.id.as_str() {
            "app.about" => Self::About,
            "app.quit" => Self::Quit,
            "app.settings" => Self::App(AppCommand::Settings),
            "file.new" => Self::NewProject,
            "file.open" => Self::App(AppCommand::OpenFile),
            "file.open-folder" => Self::App(AppCommand::OpenFolder),
            "file.export" => Self::App(AppCommand::ExportReport),
            "view.palette" => Self::Palette,
            "view.theme" => Self::App(AppCommand::ToggleTheme),
            "view.simple" => Self::Mode(Mode::Beginner),
            "view.advanced" => Self::Mode(Mode::Experienced),
            "view.clean-room" => Self::Deep(false),
            "view.deep" => Self::Deep(true),
            "view.fullscreen" => Self::Fullscreen,
            "help.updates" => Self::Updates,
            "help.website" => Self::Url(REPO),
            "help.report" => Self::Url(NEW_ISSUE),
            id => Self::Edit(EDIT_COMMANDS.iter().find(|(edit_id, _, _, _)| *edit_id == id)?.3),
        })
    }

    /// First run leaves About, updates, Help, fullscreen and text editing available; a modal
    /// leaves text editing and the guarded application close available, not drawing actions.
    fn allowed(self, ready: bool, modal: bool) -> bool {
        match self {
            Self::Edit(_) | Self::Quit | Self::Minimize => true,
            _ if modal => false,
            Self::About | Self::Updates | Self::Url(_) | Self::Fullscreen => true,
            _ => ready,
        }
    }
}

fn event_action(event: Event) -> Option<Action> {
    match event {
        Event::Click(command) => Action::from_command(&command),
        Event::Tap(chord) | Event::Key(chord) | Event::Repeat(chord) => {
            // Shared native text equivalents are taps when the text field has the keys. Feed
            // the very same edit path as a click, including the app's asynchronous image paste.
            EDIT_COMMANDS.iter().find(|(_, _, key, _)| Chord::parse(key).ok().as_ref() == Some(&chord)).map(|(_, _, _, edit)| Action::Edit(*edit))
        }
        _ => None,
    }
}

fn layout(ready: bool, beginner: bool, deep: bool, modal: bool) -> Layout {
    let item = |id: &str, label: &str, shortcut: &str| {
        let command = CommandRef::new(id);
        let enabled = Action::from_command(&command).is_some_and(|action| action.allowed(ready, modal));
        let mut item = Item::new(command, tr(label)).english(label).enabled(enabled);
        if let Ok(chord) = Chord::parse(shortcut) {
            item = item.shortcut(chord);
            // The app owns these established shortcuts and uses the same action for a key or
            // a mouse pick. Shared layout-assigned equivalents remain clicks as well.
            item.layout_shortcut = true;
        }
        item
    };
    let sep = || Node::Separator;
    let app = Menu::new(
        "Craft Anything",
        vec![
            item("app.about", "About Craft Anything", "").role(ItemRole::About).into(),
            item("app.settings", "Settings", "Cmd+Comma").role(ItemRole::Settings).into(),
            item("app.quit", "Quit Craft Anything", "Cmd+Q").role(ItemRole::Quit).into(),
        ],
    )
    .role(MenuRole::App);
    let file = Menu::new(
        tr("File"),
        vec![
            item("file.new", "New project", "Cmd+N").into(),
            item("file.open", "Open a file…", "Cmd+O").into(),
            item("file.open-folder", "Open a folder or app bundle…", "Cmd+Shift+O").into(),
            sep(),
            item("file.export", "Export a report (Markdown)", "").into(),
        ],
    )
    .role(MenuRole::File);
    let mut edits = Vec::new();
    for (index, (id, label, shortcut, _)) in EDIT_COMMANDS.iter().enumerate() {
        if matches!(index, 2 | 5) {
            edits.push(sep());
        }
        edits.push(item(id, label, shortcut).into());
    }
    let edit = Menu::new(tr("Edit"), edits).role(MenuRole::Edit);
    let view = Menu::new(
        tr("View"),
        vec![
            item("view.palette", "Command palette", "Cmd+K").into(),
            sep(),
            item("view.simple", "Simple", "").radio(beginner).into(),
            item("view.advanced", "Advanced", "").radio(!beginner).into(),
            sep(),
            item("view.clean-room", "Clean room", "").radio(!deep).into(),
            item("view.deep", "Deep", "").radio(deep).into(),
            sep(),
            item("view.theme", "Switch light / dark theme", "").into(),
            sep(),
            item("view.fullscreen", "Full screen", "Cmd+Ctrl+F").into(),
        ],
    )
    .role(MenuRole::View);
    let help = Menu::new(
        tr("Help"),
        vec![
            item("help.updates", "Check for Updates…", "").into(),
            sep(),
            item("help.website", "Craft Anything on GitHub", "").into(),
            item("help.report", "Report a problem…", "").into(),
        ],
    )
    .role(MenuRole::Help);
    let translate = |label: &'static str| tr(label);
    craft_menu::mac_layout(&craft_menu::MenuBar::new(vec![app, file, edit, view, help]), &LayoutOptions::new("Craft Anything").label(&translate))
}

impl MenuBar {
    pub fn install(app: &CraftApp, ctx: &egui::Context) -> Option<Self> {
        let mut driver = craft_menu::mac::install(ctx, &layout(app.settings.first_run_done, app.beginner(), app.settings.deep_mode, false).bar)?;
        driver.set_modal_rules(ModalRules::default().in_dialogs(std::iter::once("app.quit").chain(EDIT_COMMANDS.iter().map(|(id, _, _, _)| *id))));
        Some(Self { driver, raw_menu_input: craft_menu_input::NativeMenuInput::default(), pending: Vec::new(), about: false })
    }
}

/// Turns the Edit items picked since the last frame into input for the frame about to start,
/// using the shared native menu's event drain and dismissal filter. Other picks wait for update.
pub fn feed(app: &mut CraftApp, ctx: &egui::Context, input: &mut egui::RawInput) {
    let Some(bar) = app.menu_bar.as_mut() else { return };
    let installing = app.updates.installing();
    bar.driver.set_gate(Gate::default().modal(app.state.settings_open || bar.about || installing).text_editing(ctx.text_edit_focused()));
    let mut edits = Vec::new();
    for action in bar.driver.poll_raw_events(|tracking| bar.raw_menu_input.dismiss(tracking, input)).into_iter().filter_map(event_action) {
        if installing {
            continue;
        }
        match action {
            Action::Edit(edit) => edits.push(edit),
            action => bar.pending.push(action),
        }
    }
    let command = command_held(ctx, input);
    insert(input, &edits, command, clipboard_text);
}

/// Cmd was held for the frame about to start: a shortcut, not the mouse, picked the item. The last
/// pass's state alone misses a Cmd pressed since, together with the shortcut, which only `input`'s
/// modifier changes show (egui 0.36's `RawInput` carries no modifier state of its own).
fn command_held(ctx: &egui::Context, input: &egui::RawInput) -> bool {
    ctx.input(|i| i.modifiers.command) || input.events.iter().any(|e| matches!(e, egui::Event::ModifiersChanged(m) if m.command))
}

/// Puts what `edits`' shortcuts send through egui-winit ahead of the frame's events, in the order
/// they were picked. The menu takes a shortcut's press. Its release reached egui before 0.37, and
/// may have been queued already: a Cmd+V release seen before the paste reads as a pasted picture
/// ([`crate::paste`]). With Cmd up (`command`), Paste was picked with the mouse and no release
/// follows it, so one is added: else the next Cmd+V's would read as this text paste's.
fn insert(input: &mut egui::RawInput, edits: &[Edit], command: bool, clipboard: impl Fn() -> Option<String>) {
    let cmd = egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND;
    let key = |key, modifiers| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec();
    let mut sent = Vec::new();
    for edit in edits {
        match edit {
            Edit::Undo => sent.extend(key(egui::Key::Z, cmd)),
            Edit::Redo => sent.extend(key(egui::Key::Z, cmd | egui::Modifiers::SHIFT)),
            Edit::SelectAll => sent.extend(key(egui::Key::A, cmd)),
            Edit::Cut => sent.push(egui::Event::Cut),
            Edit::Copy => sent.push(egui::Event::Copy),
            Edit::Paste => {
                if let Some(text) = clipboard().map(|t| t.replace("\r\n", "\n")).filter(|t| !t.is_empty()) {
                    sent.push(egui::Event::Paste(text));
                    if !command {
                        sent.push(egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::NONE });
                    }
                } else if input.focused {
                    // Like egui-winit: no text, so its picture. Empty here, since the clipboard is
                    // read on a worker, which says so when it holds none ([`crate::paste`]). Not
                    // with another of the app's windows in front: this one's boxes weren't meant.
                    sent.push(egui::Event::PasteImage(Default::default()));
                }
            }
        }
    }
    input.events.splice(0..0, sent);
}

/// The clipboard's text; `None` when it holds none or can't be read.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok()
}

/// Runs deferred actions on the UI thread, including hidden-window logic ticks.
pub fn update(app: &mut CraftApp, ctx: &egui::Context) {
    let Some(bar) = app.menu_bar.as_mut() else { return };
    let picked = std::mem::take(&mut bar.pending);
    for action in picked {
        // A prior action in this batch may just have opened Settings/About. Recheck the gate at
        // execution, not only when the native bar reported the choice.
        let modal = app.state.settings_open || app.menu_bar.as_ref().is_some_and(|bar| bar.about);
        if app.updates.installing() || !action.allowed(app.settings.first_run_done, modal) {
            continue;
        }
        match action {
            Action::Updates => app.updates.check(ctx),
            Action::Quit => crate::closing::quit(ctx),
            Action::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            Action::About => {
                if let Some(bar) = app.menu_bar.as_mut() {
                    bar.about = true;
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            Action::Fullscreen => ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)))),
            Action::Url(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            Action::Edit(_) => {}
            Action::App(c) => palette::run_app_command(app, c),
            Action::NewProject => app.state.screen = Screen::Home,
            Action::Palette => palette::toggle(app),
            Action::Mode(m) => app.set_mode(m),
            Action::Deep(on) => app.set_deep(on),
        }
    }
    let modal = app.state.settings_open || app.menu_bar.as_ref().is_some_and(|bar| bar.about) || app.updates.installing();
    let layout = layout(app.settings.first_run_done, app.beginner(), app.settings.deep_mode, modal);
    if let Some(bar) = app.menu_bar.as_mut() {
        bar.driver.set_gate(Gate::default().modal(modal).text_editing(ctx.text_edit_focused()));
        let key = layout.bar.clone();
        for clash in bar.driver.sync_with(&key, || layout) {
            log::info!("Craft Anything native menu: {clash:?}");
        }
    }
}

/// Dismiss the topmost native About dialog before any underlying Escape handling.
pub(crate) fn dismiss_about(app: &mut CraftApp) -> bool {
    app.menu_bar.as_mut().is_some_and(|bar| std::mem::replace(&mut bar.about, false))
}

/// About is also available during first-run setup; use the same app-name/version content as
/// Settings on non-macOS, without bypassing the first-run application gate.
pub fn show_about(app: &mut CraftApp, ctx: &egui::Context) {
    let Some(bar) = app.menu_bar.as_mut() else { return };
    if !bar.about {
        return;
    }
    let resp = egui::Modal::new(egui::Id::unique("native-about")).show(ctx, |ui| {
        crate::settings_ui::about(ui);
        ui.button(tr("Close")).clicked()
    });
    if resp.inner || resp.should_close() {
        bar.about = false;
    }
}

#[cfg(test)]
pub(crate) fn test_menu_with_quit() -> MenuBar {
    struct Empty;
    impl craft_menu::Backend for Empty {
        fn sync(&mut self, _: &craft_menu::MenuBar) {}
        fn drain(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn attach(&mut self, _: craft_menu::Dispatch) {}
    }
    MenuBar {
        driver: NativeMenu::new(Box::new(Empty)),
        raw_menu_input: craft_menu_input::NativeMenuInput::default(),
        pending: vec![Action::Quit],
        about: false,
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Edit, command_held, event_action, insert, layout};
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn escape_closes_about_without_leaving_the_project() {
        let ctx = egui::Context::default();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.state.screen = crate::state::Screen::Project;
        let mut menu = super::test_menu_with_quit();
        menu.pending.clear();
        menu.about = true;
        app.menu_bar = Some(menu);
        let input = egui::RawInput {
            events: vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.shortcuts(ui.ctx()));
        output.textures_delta.clear();
        assert!(!app.menu_bar.as_ref().unwrap().about);
        assert!(matches!(app.state.screen, crate::state::Screen::Project));
    }

    #[test]
    fn shared_menu_keeps_first_run_gate_and_edit_equivalents() {
        use craft_menu::{Chord, CommandRef, Event, MenuRole};
        let initial = layout(false, true, false, false).bar;
        let items = initial.items();
        let enabled = |id| items.iter().find(|i| i.command.id == id).is_some_and(|i| i.enabled);
        assert!(!enabled("file.new"));
        assert!(!enabled("app.settings"));
        assert!(enabled("app.about"));
        assert!(enabled("app.quit"));
        assert!(enabled("edit.paste"));
        assert!(initial.menu(MenuRole::Window).is_some());
        assert!(matches!(event_action(Event::Click(CommandRef::new("edit.paste"))), Some(Action::Edit(Edit::Paste))));
        assert!(matches!(event_action(Event::Tap(Chord::parse("Cmd+V").expect("valid chord"))), Some(Action::Edit(Edit::Paste))));
        assert!(!Action::NewProject.allowed(true, true), "a queued action behind a newly opened modal is refused");
        assert!(Action::Edit(Edit::Paste).allowed(false, true));
        assert!(Action::Quit.allowed(false, true));
        let active = layout(true, false, true, false).bar;
        assert_eq!(active.items().iter().find(|i| i.command.id == "view.deep").and_then(|i| i.kind.checked()), Some(true));
    }

    /// A text box shown each frame; `.1` counts the frames that asked for a pasted picture.
    fn text_box(text: &str) -> egui_kittest::Harness<'static, (String, usize)> {
        let mut h = crate::test_harness::builder().build_ui_state(
            |ui, (text, pictures): &mut (String, usize)| {
                ui.add(egui::TextEdit::multiline(text).hint_text("Message"));
                *pictures += usize::from(crate::paste::picture_wanted(ui.ctx()));
            },
            (text.to_owned(), 0),
        );
        h.get_by_role(egui::accesskit::Role::MultilineTextInput).focus();
        h.run();
        h
    }

    /// Picks `edit` with the mouse, `clipboard` holding that text; what the frame that took it copied.
    fn pick(h: &mut egui_kittest::Harness<'static, (String, usize)>, edit: Edit, clipboard: Option<&str>) -> Option<String> {
        picks(h, &[edit], false, clipboard)
    }

    /// Picks `edits` in one frame, by their shortcuts (`command` held) or the mouse.
    fn picks(h: &mut egui_kittest::Harness<'static, (String, usize)>, edits: &[Edit], command: bool, clipboard: Option<&str>) -> Option<String> {
        insert(h.input_mut(), edits, command, || clipboard.map(str::to_owned));
        h.step();
        let copied = h.output().platform_output.commands.iter().find_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        });
        h.run();
        copied
    }

    #[test]
    fn edit_items_act_on_the_text_box_being_typed_in() {
        let mut h = text_box("hello");
        pick(&mut h, Edit::SelectAll, None);
        assert_eq!(pick(&mut h, Edit::Copy, None).as_deref(), Some("hello"));
        assert_eq!(h.state().0, "hello", "copying leaves the text");
        assert_eq!(pick(&mut h, Edit::Cut, None).as_deref(), Some("hello"));
        assert!(h.state().0.is_empty(), "{}", h.state().0);
        pick(&mut h, Edit::Undo, None);
        assert_eq!(h.state().0, "hello");
        pick(&mut h, Edit::Redo, None);
        assert!(h.state().0.is_empty(), "{}", h.state().0);
        pick(&mut h, Edit::Paste, Some("line\r\nnext"));
        assert_eq!(h.state().0, "line\nnext");
        // Nothing on the clipboard is text: nothing typed.
        pick(&mut h, Edit::Paste, None);
        assert_eq!(h.state().0, "line\nnext");
    }

    #[test]
    fn pasting_text_from_the_keyboard_doesnt_look_for_a_picture() {
        let mut h = text_box("");
        // Cmd+V released fast: the release reached egui before the menu's paste.
        let release = egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::COMMAND };
        h.input_mut().events.push(release);
        picks(&mut h, &[Edit::Paste], true, Some("hi"));
        assert_eq!(h.state().0, "hi");
        assert_eq!(h.state().1, 0, "no picture is looked for");
    }

    /// Text pasted with the mouse has no key release after it, so it must not make the next Cmd+V
    /// of a picture read as a text paste.
    #[test]
    fn pasting_text_with_the_mouse_doesnt_hide_the_next_picture_paste() {
        let mut h = text_box("");
        pick(&mut h, Edit::Paste, Some("hi"));
        assert_eq!(h.state().0, "hi");
        // Cmd+V with only a picture on the clipboard, and a release after it, as before egui 0.37.
        picks(&mut h, &[Edit::Paste], true, None);
        let release = egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::COMMAND };
        h.input_mut().events.push(release);
        h.run();
        assert_eq!(h.state().1, 1, "the picture is looked for");
    }

    /// #847: with only a picture on the clipboard, Paste asks for it by mouse as by Cmd+V, and an
    /// earlier copy or text paste, which no key release follows, doesn't stand in its way.
    #[test]
    fn pasting_with_no_text_on_the_clipboard_asks_for_its_picture() {
        for command in [false, true] {
            let mut h = text_box("note");
            picks(&mut h, &[Edit::Copy], command, None);
            picks(&mut h, &[Edit::Paste], command, None);
            assert_eq!(h.state(), &("note".to_owned(), 1), "after a copy, command: {command}");
            picks(&mut h, &[Edit::Paste], command, Some("hi"));
            assert_eq!(h.state().1, 1, "text is only typed, command: {command}");
            picks(&mut h, &[Edit::Paste], command, None);
            assert_eq!(h.state().1, 2, "after a text paste, command: {command}");
            // The activity log's window is in front: the box behind it isn't where it goes.
            h.input_mut().focused = false;
            picks(&mut h, &[Edit::Paste], command, None);
            assert_eq!(h.state().1, 2, "in another window, command: {command}");
        }
    }

    /// Cmd and the Paste shortcut can both arrive between two frames, while the last frame saw no
    /// Cmd. Taken for a mouse pick, the paste got a V release of its own, which cleared the pasted
    /// text's mark, and the real release then asked for a picture as well.
    #[test]
    fn a_shortcut_and_its_cmd_in_one_frame_are_the_keyboards() {
        let mut h = text_box("");
        let cmd = egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND;
        h.input_mut().events.push(egui::Event::ModifiersChanged(cmd));
        let command = command_held(&h.ctx, h.input());
        insert(h.input_mut(), &[Edit::Paste], command, || Some("hi".to_owned()));
        h.step();
        let release = egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: cmd };
        h.input_mut().events.push(release);
        h.run();
        assert_eq!(h.state().0, "hi");
        assert_eq!(h.state().1, 0, "no picture is looked for");
    }

    /// Cmd+V pressed and let go entirely between two frames: Cmd is already up again, but the
    /// frame's own modifier changes still show it went down, so the paste is the keyboard's.
    #[test]
    fn a_shortcut_pressed_and_released_between_frames_is_the_keyboards() {
        let mut h = text_box("");
        let cmd = egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND;
        let release = egui::Event::Key { key: egui::Key::V, physical_key: None, pressed: false, repeat: false, modifiers: cmd };
        h.input_mut().events.extend([egui::Event::ModifiersChanged(cmd), release, egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        let command = command_held(&h.ctx, h.input());
        insert(h.input_mut(), &[Edit::Paste], command, || Some("hi".to_owned()));
        h.run();
        assert_eq!(h.state().0, "hi");
        assert_eq!(h.state().1, 0, "no picture is looked for");
    }

    /// Edits picked before one frame run in the order they were picked.
    #[test]
    fn edits_picked_in_one_frame_keep_their_order() {
        let mut h = text_box("hello");
        picks(&mut h, &[Edit::SelectAll, Edit::Paste], true, Some("new"));
        assert_eq!(h.state().0, "new");
    }

    /// An empty repository field made Help open a local folder instead of the web page.
    #[test]
    fn help_links_are_web_pages() {
        for url in [super::REPO, super::NEW_ISSUE] {
            assert!(url.starts_with("https://github.com/"), "{url}");
        }
    }
}
