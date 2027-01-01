//! The Craft UI runtime (storytold/craft-libs) in this app, and the app's theme as a Craft UI theme.
//!
//! Craft UI's shared controls draw from the runtime's theme, not from [`Tokens`] or egui's visuals,
//! so before the app can show one it adds the runtime and tells it each frame which theme, mode,
//! motion and scale the app is in ([`frame`]). Nothing is drawn by Craft UI yet:
//! this module only makes a control added later take the app's colours (R2.15).
//!
//! The runtime owns a few of egui's options once it is added. The ones this app sets itself stay
//! as they were: the quit shortcuts, the wheel's modifiers and the zoom, which
//! stays the app's own ([`frame`] hands the runtime the zoom factor egui already has).

use crate::theme::{ThemeKind, Tokens};
use craft_keymap::Overrides;
use craft_theme::{ColorToken, ContrastChoice, Mode, MotionChoice, Rgba, ThemeDef, ThemeId, Variants};
use craft_ui::runtime::commands::CommandInput;
use craft_ui::runtime::env::{RootEnv, Scale};
use craft_ui::runtime::frame::{FrameInput, set_input};
use craft_ui::runtime::install::WheelModifiers;
use craft_ui::runtime::keys::{Intent, with_window_intents};
use craft_ui::runtime::{InstallError, InstallSpec};
use craft_window::system::NoWindows;
use egui::Color32;
use std::sync::{Arc, OnceLock};

/// The id of the app's theme among Craft UI's themes.
const THEME_ID: &str = "craft-anything";

/// Whether `ctx` has the runtime: true once [`install`] added it, false when it could not.
fn installed(ctx: &egui::Context) -> Option<bool> {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("craft-ui-runtime-installed")))
}

/// Adds the Craft UI runtime to `ctx`. Only between passes: the runtime's hooks run at a pass's
/// begin and end, so a pass under way would end without having begun for it.
fn install(ctx: &egui::Context) -> bool {
    // The runtime takes quit, the zoom keys and the wheel's modifiers as its own at install. All
    // stay as egui has them here: the app's Quit, its zoom and its scrolling are unchanged.
    let (quit, zoom_keys) = ctx.options(|o| (o.quit_shortcuts.clone(), o.zoom_with_keyboard));
    let (zoom, sideways) = ctx.options(|o| (o.input_options.zoom_modifier, o.input_options.horizontal_scroll_modifier));
    let mut spec = InstallSpec::new(Default::default(), Arc::new(NoWindows));
    spec.wheel = WheelModifiers::new(zoom, sideways);
    let added = match craft_ui::install(ctx, spec) {
        Ok(()) => {
            ctx.options_mut(|o| {
                o.quit_shortcuts = quit;
                o.zoom_with_keyboard = zoom_keys;
            });
            true
        }
        Err(InstallError::AlreadyInstalled) => true,
        Err(e) => {
            log::warn!("the Craft UI runtime was not added, so shared controls draw in its default theme: {e}");
            false
        }
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("craft-ui-runtime-installed"), added));
    added
}

/// Tells the runtime what the frame about to be drawn is in: the app's theme in `kind`'s mode,
/// whether motion is reduced, and the zoom egui has. The first call adds the runtime to `ctx`.
/// Call it before the pass, from `eframe::App::raw_input_hook`: a context that only ever draws
/// one panel inside a pass (a test) never gets the runtime, and draws as it did.
pub fn frame(ctx: &egui::Context, kind: ThemeKind, reduced_motion: bool) {
    if !installed(ctx).unwrap_or_else(|| install(ctx)) {
        return;
    }
    static BASE: OnceLock<RootEnv> = OnceLock::new();
    // One root kept for the whole run, so the sizes keep the identity the runtime caches tokens by.
    let mut root = BASE
        .get_or_init(|| match theme() {
            Some(theme) => RootEnv::new().library_theme(theme),
            None => RootEnv::new(),
        })
        .clone();
    root.mode = mode(kind).into();
    root.contrast = ContrastChoice::Standard;
    root.motion = if reduced_motion { MotionChoice::Reduced } else { MotionChoice::Full };
    // The zoom is the app's (Settings and its own keys): the runtime is handed what egui has.
    root.scale = Scale::new(ctx.zoom_factor());
    // Ctrl with the wheel stays what egui makes of it.
    root.ctrl_wheel_pinch = false;
    set_input(ctx, FrameInput::new(root).commands(CommandInput::new().overrides(no_shortcuts())));
}

/// The runtime's own shortcuts, all unbound but the edit ones. Craft UI's command sets come with
/// default keys (F6, F10, Cmd+Q and more) that the runtime takes out of the input before the
/// app's panels read it. The app's shortcuts are its own (`keys`), so none of the runtime's is
/// bound here; the edit keys (copy, paste, undo) stay, which a text field reads from egui as before.
fn no_shortcuts() -> Arc<Overrides> {
    static NONE: OnceLock<Arc<Overrides>> = OnceLock::new();
    Arc::clone(NONE.get_or_init(|| {
        let mut overrides = Overrides::new();
        for set in craft_ui::runtime::commands::sets() {
            for def in (set.defs)().unwrap_or_default() {
                if !def.defaults.is_empty() && !def.command.id.starts_with("edit.") {
                    overrides.insert(def.command.key(), Vec::new());
                }
            }
        }
        Arc::new(overrides)
    }))
}

/// Gives egui back the key the runtime keeps for its own window while nothing has the keyboard:
/// Escape, which it takes out of the input and reads as the window's Cancel. The app's panels
/// read Escape from egui's input, so it goes back into it as the key press it was. Call it at
/// the start of the pass, before any panel reads the input. A Craft UI dialog shown later in the
/// pass would then not get that Escape: when the app has one, it takes its Escape before this.
pub fn keys_to_egui(ctx: &egui::Context) {
    if installed(ctx) != Some(true) {
        return;
    }
    let mut keys = Vec::new();
    with_window_intents(ctx, false, |window| {
        if window.take(Intent::Cancel) {
            keys.push(egui::Key::Escape);
        }
        !keys.is_empty()
    });
    ctx.input_mut(|i| {
        let modifiers = i.modifiers;
        for key in keys {
            i.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
        }
    });
}

/// The Craft UI mode `kind` is drawn in.
pub fn mode(kind: ThemeKind) -> Mode {
    match kind {
        ThemeKind::Studio => Mode::Dark,
        ThemeKind::StudioLight => Mode::Light,
    }
}

/// The app's theme as a Craft UI theme: the suite's default with every colour the app has a
/// token for fixed to that token, Studio in dark mode and Studio Light in light mode. None only
/// if Craft UI came without its built-in themes, which its own tests rule out.
pub fn theme() -> Option<Arc<ThemeDef>> {
    static THEME: OnceLock<Option<Arc<ThemeDef>>> = OnceLock::new();
    THEME
        .get_or_init(|| {
            let builtins = craft_theme::builtins();
            let suite = ThemeId::suite_default();
            let mut def = builtins.iter().find(|t| t.id == suite).or(builtins.first())?.clone();
            def.id = ThemeId::parse(THEME_ID).ok()?;
            def.name = "Craft Anything".into();
            def.variants = Variants::Both;
            def.apps.clear();
            for kind in ThemeKind::ALL {
                let pins = match mode(kind) {
                    Mode::Light => &mut def.pins.light,
                    Mode::Dark => &mut def.pins.dark,
                };
                for (token, colour) in pinned(&Tokens::for_kind(kind)) {
                    pins.refs.remove(&token);
                    pins.colors.insert(token, rgba(colour));
                }
            }
            Some(Arc::new(def))
        })
        .clone()
}

/// Each Craft UI colour the app has a token for, with that token's colour in `t`.
pub fn pinned(t: &Tokens) -> Vec<(ColorToken, Color32)> {
    use ColorToken as C;
    vec![
        (C::SurfaceBackground, t.canvas),
        (C::SurfaceCanvas, t.canvas),
        (C::SurfacePage, t.canvas),
        (C::SurfacePanel, t.card),
        (C::SurfaceChrome, t.chrome),
        (C::SurfaceRaised, t.raised),
        (C::SurfaceControl, t.field),
        (C::SurfaceSunken, t.code_bg),
        (C::SurfaceShadow, t.shadow),
        (C::TextNormal, t.text),
        (C::TextMuted, t.text_dim),
        (C::TextFaint, t.text_faint),
        (C::TextOnAccent, t.on_accent),
        (C::LineDivider, t.separator),
        (C::LineBorder, t.card_border),
        (C::LineControlEdge, t.field_border),
        (C::LineFocus, t.accent_ink),
        (C::AccentSolid, t.accent),
        (C::AccentHover, t.accent_hover),
        (C::AccentSoft, t.accent_soft),
        (C::AccentText, t.accent_ink),
        (C::StatusGoodFg, t.success),
        (C::StatusGoodBg, t.success_soft),
        (C::StatusWarnFg, t.warning),
        (C::StatusWarnBg, t.warning_soft),
        (C::StatusBadFg, t.danger),
        (C::StatusBadBg, t.danger_soft),
        (C::StatusInfoFg, t.info),
        (C::StatusInfoBg, t.info_soft),
        (C::StateHover, t.hover),
        (C::StatePressed, t.pressed),
    ]
}

/// `c` as Craft UI holds a colour: straight alpha.
fn rgba(c: Color32) -> Rgba {
    Rgba(c.to_srgba_unmultiplied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_theme::{Appearance, Contrast, Size, TextSize};

    /// What the runtime resolves the app's theme to holds the app's own colour for every token the
    /// app has one for, in both themes: a shared control then draws in the colours of the screen
    /// it is on. A pin the resolver moved, or a mode that took the other theme's colours, fails.
    #[test]
    fn the_runtime_theme_holds_the_apps_colours_in_both_themes() {
        for kind in ThemeKind::ALL {
            let appearance =
                Appearance { mode: mode(kind), contrast: Contrast::Standard, size: Size::default(), text_size: TextSize::default(), reduced_motion: false };
            let theme = theme().expect("Craft UI has its built-in themes");
            let resolved = craft_theme::resolve(&theme, appearance, None);
            assert_eq!(resolved.variant_used, mode(kind), "{kind:?} has its own variant");
            let t = Tokens::for_kind(kind);
            for (token, colour) in pinned(&t) {
                assert_eq!(resolved.tokens.color(token), rgba(colour), "{kind:?}: {}", token.path());
            }
        }
    }

    /// Adding the runtime changes none of the egui options the app relies on: its quit shortcut,
    /// its own zoom keys and zoom factor, and the wheel's modifiers. The runtime clears or sets
    /// each of them at install, so a missed one would change Quit, zoom or scrolling.
    #[test]
    fn adding_the_runtime_keeps_quit_zoom_and_the_wheel_as_they_were() {
        let ctx = egui::Context::default();
        ctx.set_zoom_factor(1.3);
        let options = |ctx: &egui::Context| {
            ctx.options(|o| (o.quit_shortcuts.clone(), o.zoom_with_keyboard, o.input_options.zoom_modifier, o.input_options.horizontal_scroll_modifier))
        };
        let before = options(&ctx);
        assert!(!before.0.is_empty() && before.1, "egui starts with a quit shortcut and its zoom keys, which the runtime would clear");
        frame(&ctx, ThemeKind::Studio, false);
        assert_eq!(installed(&ctx), Some(true), "the first frame adds the runtime");
        assert_eq!(options(&ctx), before);
        // A pass, then the next frame: the runtime's hooks ran for it, and the zoom is still the app's.
        let pass = |ctx: &egui::Context| ctx.run_pass(egui::RawInput::default(), |_| {}).textures_delta.clear();
        pass(&ctx);
        frame(&ctx, ThemeKind::StudioLight, true);
        pass(&ctx);
        assert_eq!(ctx.zoom_factor(), 1.3);
        assert_eq!(options(&ctx), before);
    }

    /// With nothing holding the keyboard, a key reaches the app's panels through egui exactly once,
    /// as it does without the runtime: the keys the runtime reads for its own window or binds to
    /// its own commands (Escape, Enter, the arrows, Tab, F6, F10) are the app's here.
    #[test]
    fn a_key_with_nothing_focused_reaches_egui_once() {
        use egui::Key;
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        for key in [Key::Escape, Key::Enter, Key::ArrowDown, Key::ArrowLeft, Key::Tab, Key::F6, Key::F10, Key::PageDown, Key::A] {
            frame(&ctx, ThemeKind::Studio, false);
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            let mut presses = 0;
            ctx.run_pass(input, |ctx| {
                keys_to_egui(ctx);
                presses = ctx.input(|i| i.num_presses(key));
            })
            .textures_delta
            .clear();
            seen.push((key, presses));
            // The key's release, and a pass with no input, so the next key starts from rest.
            for events in [vec![egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: egui::Modifiers::NONE }], vec![]] {
                frame(&ctx, ThemeKind::Studio, false);
                ctx.run_pass(egui::RawInput { events, ..Default::default() }, keys_to_egui).textures_delta.clear();
            }
        }
        let not_once: Vec<_> = seen.into_iter().filter(|(_, presses)| *presses != 1).collect();
        assert!(not_once.is_empty(), "keys egui did not see exactly once, with how often it saw them: {not_once:?}");
    }
}
