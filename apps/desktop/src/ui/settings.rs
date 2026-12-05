//! Settings route: appearance mode, preferred preset per appearance, theme import.

use crate::ui::theme::{Appearance, AppearanceMode, apply, is_dark};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, button::Button, h_flex, v_flex};
use gpui_kit::*;

pub struct SettingsView;

fn change(window: &mut Window, cx: &mut App, edit: impl FnOnce(&mut Appearance)) {
    let appearance = cx.global_mut::<Appearance>();
    edit(appearance);
    appearance.save();
    apply(is_dark(window.appearance()), cx);
}

fn import_theme(window: &mut Window, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Import theme".into()),
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx
                .background_spawn({
                    let path = path.clone();
                    async move { std::fs::read_to_string(path) }
                })
                .await;
            let _ = cx.update(|window, cx| {
                let file = path
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "theme.json".into());
                let appearance = cx.global_mut::<Appearance>();
                appearance.notice = Some(match read {
                    Err(e) => Err(format!("could not read {}: {e}", path.display())),
                    Ok(json) => appearance
                        .import(&file, &json)
                        .map(|names| format!("Imported {}", names.join(", "))),
                });
                apply(is_dark(window.appearance()), cx);
            });
        })
        .detach();
}

fn section(title: &'static str) -> Div {
    v_flex()
        .gap_2()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let appearance = cx.global::<Appearance>();
        let prefs = appearance.prefs.clone();
        let modes = [
            (AppearanceMode::System, "System"),
            (AppearanceMode::Light, "Light"),
            (AppearanceMode::Dark, "Dark"),
        ];
        let presets = |dark: bool| {
            let current = if dark { &prefs.dark } else { &prefs.light };
            h_flex().gap_2().children(appearance.presets(dark).map(|t| {
                let name = t.name.to_string();
                Button::new(SharedString::from(format!("preset-{name}")))
                    .outline()
                    .label(name.clone())
                    .selected(*current == name)
                    .on_click(move |_, window, cx| {
                        let name = name.clone();
                        change(window, cx, |a| {
                            if dark {
                                a.prefs.dark = name
                            } else {
                                a.prefs.light = name
                            }
                        })
                    })
            }))
        };
        let notice = appearance.notice.clone().map(|n| match n {
            Ok(text) => div().text_color(cx.theme().muted_foreground).child(text),
            Err(text) => div().text_color(cx.theme().danger).child(text),
        });

        v_flex()
            .id("settings")
            .gap_6()
            .child(
                section("Appearance").child(h_flex().gap_2().children(modes.map(
                    |(mode, label)| {
                        Button::new(label)
                            .outline()
                            .label(label)
                            .selected(prefs.mode == mode)
                            .on_click(move |_, window, cx| {
                                change(window, cx, |a| a.prefs.mode = mode)
                            })
                    },
                ))),
            )
            .child(section("Light theme").child(presets(false)))
            .child(section("Dark theme").child(presets(true)))
            .child(
                section("Import").child(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("import-theme")
                                .outline()
                                .label("Import theme…")
                                .on_click(|_, window, cx| import_theme(window, cx)),
                        )
                        .children(notice),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::change;
    use crate::ui::shell::tests::open_shell;
    use crate::ui::theme::{AppearanceMode, ThemePrefs};
    use gpui::TestAppContext;
    use gpui_kit::component::theme::Theme;

    #[gpui::test]
    fn mode_and_preset_changes_apply_immediately(cx: &mut TestAppContext) {
        let (mut cx, _) = open_shell(cx);
        cx.update(|window, cx| {
            change(window, cx, |a| {
                a.prefs.mode = AppearanceMode::Dark;
                a.prefs.dark = "Midnight".into();
            });
            assert!(Theme::global(cx).is_dark());
            assert_eq!(Theme::global(cx).theme_name().as_ref(), "Midnight");
            change(window, cx, |a| a.prefs.mode = AppearanceMode::Light);
            assert_eq!(Theme::global(cx).theme_name().as_ref(), "Paper");
        });
        cx.simulate_keystrokes(crate::state::navigation::Route::Settings.shortcut());
        cx.run_until_parked();
    }

    #[test]
    fn preferences_round_trip_through_toml() {
        let prefs = ThemePrefs {
            mode: AppearanceMode::Dark,
            light: "Daylight".into(),
            dark: "Midnight".into(),
        };
        let dir = std::env::temp_dir().join(format!("load-scope-prefs-{}", std::process::id()));
        let path = dir.join("settings.toml");
        persistence::save(&path, &prefs).unwrap();
        assert_eq!(persistence::load::<ThemePrefs>(&path).unwrap(), prefs);
        // Unknown or missing keys fall back to defaults rather than failing.
        std::fs::write(&path, "mode = \"light\"\n").unwrap();
        let partial: ThemePrefs = persistence::load(&path).unwrap();
        assert_eq!(
            (partial.mode, partial.dark.as_str()),
            (AppearanceMode::Light, "Graphite")
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
