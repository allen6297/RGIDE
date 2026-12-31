use gpui::*;
use gpui_component::{Theme, ThemeMode};
use rgide::app::{self, open_main_window};
use rgide::highlight::register_rosegold;
use rgide::icons::AppAssets;
use rgide::launch::parse_args;

fn main() {
    let launch = parse_args(std::env::args().skip(1));

    gpui_platform::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            register_rosegold();
            rgide::ext::language::register_languages(
                &rgide::ext::ExtensionCatalog::reload().languages(),
            );
            let settings = rgide::settings::Settings::load();
            let mode = if settings.theme == "light" {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            };
            Theme::change(mode, None, cx);
            cx.activate(true);

            // `KeyBinding::new` does not resolve the `secondary-` alias, so bind
            // both Ctrl and Cmd. Ctrl is the Windows/Linux shortcut; Cmd is macOS.
            cx.bind_keys([
                KeyBinding::new("ctrl-shift-o", app::OpenFolder, None),
                KeyBinding::new("cmd-shift-o", app::OpenFolder, None),
                KeyBinding::new("ctrl-o", app::OpenFile, None),
                KeyBinding::new("cmd-o", app::OpenFile, None),
                KeyBinding::new("ctrl-s", app::Save, None),
                KeyBinding::new("cmd-s", app::Save, None),
                KeyBinding::new("ctrl-shift-s", app::SaveAll, None),
                KeyBinding::new("cmd-shift-s", app::SaveAll, None),
                KeyBinding::new("ctrl-n", app::NewFile, None),
                KeyBinding::new("cmd-n", app::NewFile, None),
                KeyBinding::new("ctrl-b", app::ToggleExplorer, None),
                KeyBinding::new("cmd-b", app::ToggleExplorer, None),
                KeyBinding::new("ctrl-j", app::ToggleOutput, None),
                KeyBinding::new("cmd-j", app::ToggleOutput, None),
                KeyBinding::new("shift-alt-f", app::Format, None),
                KeyBinding::new("f5", app::Run, None),
                KeyBinding::new("f9", app::ToggleBreakpoint, None),
                KeyBinding::new("ctrl-f5", app::Debug, None),
                KeyBinding::new("ctrl-r", app::Run, None),
                KeyBinding::new("cmd-r", app::Run, None),
                KeyBinding::new("shift-f5", app::Stop, None),
                KeyBinding::new("ctrl-q", app::Quit, None),
                KeyBinding::new("cmd-q", app::Quit, None),
                KeyBinding::new("f12", gpui_component::input::GoToDefinition, Some("Input")),
                KeyBinding::new("f2", gpui_component::input::Rename, Some("Input")),
                KeyBinding::new("ctrl-shift-p", app::CommandPalette, None),
                KeyBinding::new("cmd-shift-p", app::CommandPalette, None),
                KeyBinding::new("ctrl-p", app::QuickOpen, None),
                KeyBinding::new("cmd-p", app::QuickOpen, None),
                KeyBinding::new("ctrl-shift-f", app::ProjectSearch, None),
                KeyBinding::new("cmd-shift-f", app::ProjectSearch, None),
                KeyBinding::new("shift-f12", app::FindReferences, None),
                KeyBinding::new("ctrl-.", app::QuickFix, None),
                KeyBinding::new("cmd-.", app::QuickFix, None),
                KeyBinding::new("ctrl-shift-m", app::ShowProblems, None),
                KeyBinding::new("ctrl-\\", app::SplitRight, None),
                KeyBinding::new("cmd-\\", app::SplitRight, None),
                KeyBinding::new("ctrl-shift-\\", app::SplitDown, None),
                KeyBinding::new("cmd-shift-\\", app::SplitDown, None),
                KeyBinding::new("ctrl-shift-backslash", app::SplitDown, None),
                KeyBinding::new("cmd-shift-backslash", app::SplitDown, None),
                KeyBinding::new("ctrl-,", app::OpenSettings, None),
                KeyBinding::new("cmd-,", app::OpenSettings, None),
                KeyBinding::new("ctrl-shift-t", app::ShowTests, None),
                KeyBinding::new("cmd-shift-t", app::ShowTests, None),
                KeyBinding::new("ctrl-shift-y", app::OpenRepl, None),
                KeyBinding::new("cmd-shift-y", app::OpenRepl, None),
                KeyBinding::new("ctrl-shift-d", app::OpenDiff, None),
                KeyBinding::new("cmd-shift-d", app::OpenDiff, None),
                KeyBinding::new("ctrl-alt-b", app::ToggleBlame, None),
                KeyBinding::new("cmd-alt-b", app::ToggleBlame, None),
            ]);
            rgide::app::bind_keybinding_overrides(cx, &settings.keybindings);

            cx.on_action(|_: &app::Quit, cx| cx.quit());

            open_main_window(launch, cx);
        });
}
