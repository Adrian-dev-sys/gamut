//! The Settings popup: tabs of cards like Edit game, on a copy of the settings that Save applies.
use super::*;
use crate::dialog::{self, FOOTER, HEADER, PAD};
use crate::editor::{self, gap, row, scaled};
use crate::keycheck::{self, KeyChecks};
use egui::{UiBuilder, Vec2};
use crate::workers::Latest;
use gamut_core::specialk::update::{newer, Status};
use std::path::PathBuf;

const TABS: [&str; 7] = ["Library", "Stores", "Special K", "ReShade", "DLSS", "Backups", "General"];

/// What the tabs show besides the settings.
struct Info {
    /// The SteamID Gamut found, and Special K's folder.
    steam_id: String,
    sk_dir: Option<String>,
    sk_update: Status,
    sk_installing: bool,
    reshade: Option<String>,
    reshade_latest: Latest,
    reshade_busy: bool,
    importing: bool,
    root: String,
    own_theme: bool,
    /// Names of the Steam collections deleted in Gamut.
    ignored: Vec<String>,
    /// What the last Apollo sync said.
    apollo: String,
}

/// What the buttons that work right away ask for.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Playnite,
    PlayniteFolder,
    PlayniteDescriptions,
    PlayniteExtras,
    PlayniteActivity,
    PreviewPopup,
    InstallSpecialK,
    DownloadReShade,
    EditTheme,
    BuiltInTheme,
    OpenLog,
    OpenData,
    ApolloSync,
    ApolloRemove,
}

fn popup_size(screen: Vec2) -> Vec2 {
    vec2((screen.x - 80.0).min(900.0), (screen.y * 0.86).min(860.0)).floor()
}

/// The popup around a tab's cards; `body` draws them. Returns whether to save and whether to stay open.
fn frame(ctx: &egui::Context, tab: &mut usize, changed: bool, body: impl FnOnce(&mut Ui, usize)) -> (bool, bool) {
    let size = popup_size(ctx.content_rect().size());
    let (mut save, mut open) = (false, true);
    let r = theme::popup(ctx, egui::Id::unique("Settings"), dialog::frame(ctx, theme::BG()), Color32::TRANSPARENT, |ui| {
        ui.set_min_size(size);
        ui.set_max_size(size);
        let all = Rect::from_min_size(ui.cursor().min, size);
        let (head, rest) = all.split_top_bottom_at_y(all.top() + HEADER);
        let (mid, foot) = rest.split_top_bottom_at_y(rest.bottom() - FOOTER);
        dialog::header(ui, head, "Settings", "Close without saving (Esc)", &mut open);
        let tabs = Rect::from_min_max(mid.min + vec2(PAD, 12.0), mid.max - vec2(PAD, 0.0));
        let tabs = ui.scope_builder(UiBuilder::new().max_rect(tabs), |ui| tabs_ui(ui, tab)).response.rect;
        let mid = mid.with_min_y(tabs.bottom() + 12.0);
        ui.scope_builder(UiBuilder::new().max_rect(mid), |ui| {
            // Each tab keeps its own scroll position.
            let area = ScrollArea::vertical().id_salt(("settings_body", *tab)).max_height(mid.height()).auto_shrink([false, false]);
            area.show(ui, |ui| {
                let margin = egui::Margin { left: PAD as i8, right: PAD as i8, top: 2, bottom: 14 };
                egui::Frame::new().inner_margin(margin).show(ui, |ui| body(ui, *tab));
                dialog::follow_focus(ui);
            });
        });
        save = footer(ui, foot, changed, &mut open);
    });
    (save, open && !dialog::outside(&r))
}

fn tabs_ui(ui: &mut Ui, tab: &mut usize) {
    theme::toolbar(ui, |ui| {
        for (t, label) in TABS.iter().enumerate() {
            let text = RichText::new(*label).size(theme::body() + 1.0);
            if ui.add(egui::Button::selectable(*tab == t, text).min_size(vec2(0.0, 30.0))).clicked() {
                *tab = t;
            }
        }
    });
}

/// Cancel and Save, always visible. True when Save was clicked.
fn footer(ui: &mut Ui, rect: Rect, changed: bool, open: &mut bool) -> bool {
    dialog::paint_footer(ui, rect);
    let inner = UiBuilder::new().max_rect(rect.shrink2(vec2(PAD, 0.0))).layout(Layout::right_to_left(Align::Center));
    ui.scope_builder(inner, |ui| {
        theme::raised_widgets(ui);
        if dialog::button(ui, true, "Cancel").clicked() {
            *open = false;
        }
        let save = dialog::main_button(ui, true, "Save").clicked();
        if changed {
            ui.add_space(6.0);
            ui.label(RichText::new("Unsaved changes").color(TEXT_DIM()));
        }
        save
    })
    .inner
}

/// A text field as wide as fits, with `room` left on its right.
pub(super) fn field(ui: &mut Ui, v: &mut String, hint: &str, secret: bool, room: f32) {
    let w = (ui.available_width() - scaled(room)).max(90.0);
    editor::field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(v).password(secret).hint_text(hint).desired_width(w)));
}

/// Other programs for the Tools menu: name, program and its arguments.
fn tools_card(ui: &mut Ui, tools: &mut Vec<gamut_core::config::Tool>) {
    theme::card(ui, "Tools menu", |ui| {
        ui.label(theme::note("Other programs to start from the Tools menu: an exe, or any file to open in its app."));
        let mut remove = None;
        for (i, t) in tools.iter_mut().enumerate() {
            ui.add_space(4.0);
            ui.push_id(("tool", i), |ui| {
                ui.horizontal(|ui| {
                    editor::field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut t.name).hint_text("Name").desired_width(scaled(150.0))));
                    field(ui, &mut t.path, r"C:\Tools\Program.exe", false, 400.0);
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_title("Program for the Tools menu").pick_file() {
                            t.path = p.display().to_string();
                        }
                    }
                    editor::field_ui(ui, |ui| ui.add(egui::TextEdit::singleline(&mut t.args).hint_text("Arguments").desired_width(scaled(150.0))));
                    if ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            tools.remove(i);
        }
        ui.add_space(4.0);
        if ui.button("Add program").clicked() {
            tools.push(Default::default());
        }
    });
}

/// A small number; `suffix` is its unit.
pub(super) fn number<N: egui::emath::Numeric>(ui: &mut Ui, v: &mut N, range: std::ops::RangeInclusive<N>, suffix: &str) {
    editor::field_ui(ui, |ui| ui.add(egui::DragValue::new(v).range(range).suffix(suffix)));
}

/// A checkbox for a setting that's saved as "off".
fn check_not(ui: &mut Ui, off: &mut bool, label: &str) {
    let mut on = !*off;
    if ui.checkbox(&mut on, label).changed() {
        *off = !on;
    }
}

fn choose(ui: &mut Ui, id: &str, value: &mut String, w: f32, options: &[(&str, &str)]) {
    let shown = options.iter().find(|o| o.0 == value).map_or(value.as_str(), |o| o.1).to_string();
    editor::combo(ui, id, &shown, w, |ui| {
        for (v, label) in options {
            if ui.selectable_label(value == v, *label).clicked() {
                *value = v.to_string();
            }
        }
    });
}

fn library(ui: &mut Ui, s: &mut Config, info: &Info, checks: &KeyChecks, asks: &mut Vec<Ask>) {
    theme::card(ui, "Steam", |ui| {
        row(ui, "Web API key", |ui| field(ui, &mut s.steam_api_key, "", true, 0.0));
        row(ui, "SteamID64", |ui| field(ui, &mut s.steam_id, &format!("auto: {}", info.steam_id), false, 0.0));
        row(ui, "Status", |ui| checks.status(ui, keycheck::STEAM));
        ui.hyperlink_to("Get a Steam Web API key", "https://steamcommunity.com/dev/apikey");
        ui.label(theme::note("Your profile's game details must be public, or the key must belong to this account."));
        ui.add_space(8.0);
        check_not(ui, &mut s.no_steam_collections, "Sync collections from Steam");
        ui.label(theme::note("Steam's Favorites (as \"To play\") and your own Steam collections, updated on every scan. Steam decides which Steam games are in them; games from elsewhere you add in Gamut stay."));
        if !s.steam_collections_ignored.is_empty() {
            // Asks first: clearing it brings them all back on the next scan.
            let asking = egui::Id::unique("settings_sync_again");
            ui.label(theme::note(&format!("Deleted in Gamut, not synced: {}.", info.ignored.join(", "))));
            ui.horizontal_wrapped(|ui| {
                if !ui.data(|d| d.get_temp::<bool>(asking)).unwrap_or(false) {
                    if ui.button("Sync them again…").clicked() {
                        ui.data_mut(|d| d.insert_temp(asking, true));
                    }
                    return;
                }
                ui.label(theme::note("Steam adds them back on the next scan after Save."));
                if ui.button("Sync again").clicked() {
                    s.steam_collections_ignored.clear();
                    ui.data_mut(|d| d.remove::<bool>(asking));
                }
                if ui.button("Keep them deleted").clicked() {
                    ui.data_mut(|d| d.remove::<bool>(asking));
                }
            });
        }
    });
    gap(ui);
    theme::card(ui, "Scanners", |ui| {
        check_not(ui, &mut s.no_auto_scan, "Scan for games when Gamut starts");
        ui.label(theme::note(
            "After the Steam and store sync, each scanner (Tools → Scan folders) adds new games on its own. \
             Turn it off per scanner there; games you left unticked stay out. \
             The emulator scan is off until you turn it on there.",
        ));
    });
    gap(ui);
    theme::card(ui, "SteamGridDB", |ui| {
        ui.label(theme::note("Used for covers and banners Steam doesn't have."));
        row(ui, "API key", |ui| field(ui, &mut s.steamgriddb_key, "", true, 0.0));
        row(ui, "Status", |ui| checks.status(ui, keycheck::SGDB));
        ui.hyperlink_to("Get a SteamGridDB key", "https://www.steamgriddb.com/profile/preferences/api");
    });
    gap(ui);
    theme::card(ui, "RetroAchievements", |ui| {
        ui.label(theme::note("Achievements for emulated games, matched by platform and title."));
        row(ui, "Username", |ui| field(ui, &mut s.ra_user, "", false, 0.0));
        row(ui, "Web API key", |ui| field(ui, &mut s.ra_api_key, "", true, 0.0));
        row(ui, "Status", |ui| checks.status(ui, keycheck::RETRO));
        ui.hyperlink_to("Get your RetroAchievements key", "https://retroachievements.org/settings");
    });
    gap(ui);
    theme::card(ui, "Achievement popups", |ui| {
        check_not(ui, &mut s.no_ach_popup, "Pop up new achievements in PC games with emulator achievement files");
        ui.add_enabled_ui(!s.no_ach_popup, |ui| check_not(ui, &mut s.no_ach_sound, "Play a sound with it"));
        ui.label(theme::note(
            "GSE/Goldberg, CODEX, RUNE or OnlineFix files, while Gamut runs (the tray is fine), however the game was started. \
             Shows over windowed and borderless games, not exclusive fullscreen.",
        ));
        if ui.button("Preview").clicked() {
            asks.push(Ask::PreviewPopup);
        }
    });
    gap(ui);
    theme::card(ui, "IGDB", |ui| {
        ui.label(theme::note("Metadata and covers for games not on Steam."));
        row(ui, "Client ID", |ui| field(ui, &mut s.igdb_client_id, "", false, 0.0));
        row(ui, "Client secret", |ui| field(ui, &mut s.igdb_client_secret, "", true, 0.0));
        row(ui, "Status", |ui| checks.status(ui, keycheck::IGDB));
        ui.hyperlink_to("Register a Twitch app for IGDB", "https://dev.twitch.tv/console/apps");
        ui.label(theme::note(
            "Any app name, redirect URL http://localhost, category Application Integration; needs a Twitch account with \
             two-factor sign-in.",
        ));
    });
    gap(ui);
    theme::card(ui, "DLsite", |ui| {
        ui.label(theme::note("Edit game → Fill from DLsite… looks up doujin and indie games."));
        ui.checkbox(&mut s.dlsite_adult, "Include 18+ works")
            .on_hover_text("I'm 18 or older: Gamut answers DLsite's age check for me and also searches its 18+ store.");
    });
    gap(ui);
    theme::card(ui, "Playnite", |ui| {
        ui.label(theme::note("Copies games, playtime, favorites, covers and launch settings. Close Playnite first."));
        ui.add_enabled_ui(!info.importing, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, tip, ask) in [
                    ("Import from Playnite…", "", Ask::Playnite),
                    ("Choose folder…", "For portable Playnite: the folder that contains \"library\"", Ask::PlayniteFolder),
                    (
                        "Update descriptions only",
                        "Re-reads just the descriptions (with their images) from Playnite. Nothing else changes; descriptions you edited in Gamut are kept.",
                        Ask::PlayniteDescriptions,
                    ),
                    (
                        "Links, notes and more",
                        "Brings over links, notes, your score, sorting names, other actions, scripts, install sizes and icons, for games that don't have them in Gamut yet.",
                        Ask::PlayniteExtras,
                    ),
                    (
                        "Play history",
                        "Brings over the play sessions Playnite's Game Activity recorded, for Statistics and the Sessions tab. Sessions Gamut or Steam already logged aren't doubled; playtime totals don't change.",
                        Ask::PlayniteActivity,
                    ),
                ] {
                    let r = ui.button(label);
                    let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
                    if r.clicked() {
                        asks.push(ask);
                    }
                }
            });
        });
    });
}

fn special_k(ui: &mut Ui, sk: &mut gamut_core::specialk::Settings, info: &Info, asks: &mut Vec<Ask>) {
    const MODES: [(&str, &str); 3] = [("off", "Off"), ("global", "Every game (unless turned off)"), ("selective", "Only games turned on")];
    const STOPS: [(&str, &str); 3] = [("injection", "Once it's in the game"), ("exit", "When the game exits"), ("never", "Never")];
    theme::card(ui, "Special K", |ui| {
        ui.label(theme::note("Starts Special K's injection service before a game launches. Set a game to always or never in Edit → Launch."));
        row(ui, "Inject into", |ui| choose(ui, "sk_mode", &mut sk.mode, 260.0, &MODES));
        row(ui, "Stop service", |ui| choose(ui, "sk_stop", &mut sk.stop, 260.0, &STOPS));
        let hint = info.sk_dir.as_ref().map_or("not found".into(), |p| format!("auto: {p}"));
        row(ui, "Folder", |ui| field(ui, &mut sk.path, &hint, false, 0.0));
        ui.checkbox(&mut sk.skip_anticheat, "Skip games with EasyAntiCheat or BattlEye");
    });
    gap(ui);
    theme::card(ui, "Defaults for new game profiles", |ui| {
        ui.checkbox(&mut sk.steam_overlay, "Load the Steam overlay (writes steam_appid.txt for non-Steam games)");
        ui.checkbox(&mut sk.reshade, "Enable ReShade (with a preset per game)");
        ui.checkbox(&mut sk.flip_model, "Use the flip model presentation");
        ui.checkbox(&mut sk.disable_nvidia_bloat, "Disable NVIDIA bloatware (overlay, telemetry)");
        row(ui, "Frame rate limit", |ui| {
            number(ui, &mut sk.fps_limit, 0.0..=1000.0, " fps");
            ui.label(theme::note("0 = none"));
        });
    });
    gap(ui);
    theme::card(ui, "Steam Big Picture", |ui| {
        ui.checkbox(&mut sk.bpm_overlay, "Big Picture overlay for non-Steam games while Steam is in Big Picture");
    });
    gap(ui);
    theme::card(ui, "Updates", |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut sk.check_updates, "Check for updates on");
            let channels: Vec<(&str, &str)> = gamut_core::specialk::update::CHANNELS.iter().map(|c| (*c, *c)).collect();
            choose(ui, "sk_chan", &mut sk.channel, 160.0, &channels);
        });
        match &info.sk_update {
            Status::Available(u) => _ = ui.horizontal_wrapped(|ui| {
                keycheck::dot(ui, theme::ACCENT());
                ui.label(format!("Special K {} is available (you have {}).", u.latest, u.current));
                let button = egui::Button::new(if info.sk_installing { "Installing…" } else { "Install update" });
                let r = ui.add_enabled(!info.sk_installing, button);
                if r.on_hover_text(u.notes.chars().take(1500).collect::<String>()).clicked() {
                    asks.push(Ask::InstallSpecialK);
                }
            }),
            Status::Latest { current, channel } if sk.check_updates => _ = ui.horizontal_wrapped(|ui| {
                keycheck::dot(ui, theme::GOOD());
                ui.label(format!("Special K {current} is up to date ({channel})."));
            }),
            Status::Failed if sk.check_updates => _ = ui.label(theme::note("Couldn't check for updates. Gamut will try again later.")),
            _ => {}
        }
    });
}

fn reshade(ui: &mut Ui, s: &mut gamut_core::reshade::Settings, info: &Info, asks: &mut Vec<Ask>) {
    theme::card(ui, "ReShade", |ui| {
        ui.checkbox(&mut s.enabled, "Install ReShade into games when they first start");
        ui.checkbox(&mut s.skip_anticheat, "Skip games with EasyAntiCheat or BattlEye");
        ui.label(theme::note(
            "Like ReShade's installer, with Standard effects + SweetFX, all effects off; press Home in game. \
             Games that already have ReShade (or another dxgi/d3d9 mod) are left alone. Per game: Edit → Launch.",
        ));
    });
    gap(ui);
    theme::card(ui, "Version", |ui| {
        let update = match (&info.reshade, &info.reshade_latest) {
            (Some(have), Latest::Version(v)) if newer(v, have) => Some(v),
            _ => None,
        };
        ui.horizontal_wrapped(|ui| match (&info.reshade, &info.reshade_latest) {
            (None, _) => _ = ui.label(theme::note("Not downloaded yet (happens on first use).")),
            (Some(have), Latest::Version(v)) => {
                keycheck::dot(ui, if update.is_some() { theme::ACCENT() } else { theme::GOOD() });
                ui.label(if update.is_some() { format!("ReShade {v} is available (you have {have}).") } else { format!("ReShade {have} is up to date.") });
            }
            (Some(have), Latest::Checking) => {
                ui.label(format!("Downloaded: ReShade {have}"));
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(theme::note("Checking for a newer version…"));
            }
            (Some(have), Latest::Failed) => {
                ui.label(format!("Downloaded: ReShade {have}"));
                ui.label(theme::note("Couldn't check for a newer version."));
            }
        });
        let label = match update {
            _ if info.reshade_busy => "Downloading…".into(),
            Some(v) => format!("Download {v}"),
            None if info.reshade.is_some() => "Download again".into(),
            None => "Download".into(),
        };
        let r = ui.add_enabled(!info.reshade_busy, egui::Button::new(label));
        if r.on_hover_text("Also gets the newest effects").clicked() {
            asks.push(Ask::DownloadReShade);
        }
        ui.label(theme::note(
            "New versions are used for games set up from then on; games that already have ReShade keep theirs, \
             except Vulkan games that use Gamut's shared copy.",
        ));
    });
}

/// The General tab, above Storage.
fn general(ui: &mut Ui, s: &mut Config, info: &Info, asks: &mut Vec<Ask>) {
    theme::card(ui, "Window and tray", |ui| {
        check_not(ui, &mut s.quit_on_close, "Closing the window keeps Gamut in the tray");
        ui.checkbox(&mut s.start_with_windows, "Start with Windows (in the tray)");
        ui.label(theme::note("The tray icon opens Gamut, big screen, or one of your recently played games."));
    });
    gap(ui);
    theme::card(ui, "When a game starts", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (key, label) in [("", "Leave Gamut open"), ("minimize", "Minimize Gamut"), ("tray", "Hide Gamut in the tray")] {
                ui.radio_value(&mut s.after_launch, key.to_string(), label);
            }
        });
        ui.label(theme::note("Not in big screen."));
        ui.add_enabled_ui(!s.after_launch.is_empty(), |ui| check_not(ui, &mut s.stay_away, "Bring Gamut back when the game exits"));
        ui.add_space(4.0);
        ui.checkbox(&mut s.close_launchers, "Close the store's launcher after the game (Epic, EA App, Ubisoft Connect, Battle.net, GOG Galaxy)");
        ui.label(theme::note("Only when starting the game opened it, and a minute after the game exits, so cloud saves can sync first."));
    });
    gap(ui);
    theme::card(ui, "Scripts for every game", |ui| {
        ui.label(theme::note(
            "PowerShell, around each game's own scripts (Edit game → Scripts). Before: waited for, up to 2 minutes.              After: runs when the game exits. $env:GAMUT_GAME_NAME, GAMUT_GAME_DIR and GAMUT_GAME_EXE are set.",
        ));
        for (label, v) in [("Before every game", &mut s.script_before_all), ("After every game", &mut s.script_after_all)] {
            ui.add_space(4.0);
            ui.label(label);
            editor::field_ui(ui, |ui| ui.add(egui::TextEdit::multiline(v).code_editor().desired_rows(3).desired_width(f32::INFINITY)));
        }
    });
    gap(ui);
    tools_card(ui, &mut s.tools);
    gap(ui);
    theme::card(ui, "PhoneBox", |ui| {
        ui.checkbox(&mut s.phonebox.enabled, "Show what you play on PhoneBox");
        ui.label(theme::note(
            "Sends the running game, today's and this week's playtime, recent games with covers, new achievements and the HDR state to PhoneBox on this PC. Nothing leaves this PC.",
        ));
        ui.add_enabled_ui(s.phonebox.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("PhoneBox port");
                number(ui, &mut s.phonebox.port, 1..=65535, "");
            });
        });
    });
    gap(ui);
    theme::card(ui, "Apollo (game streaming)", |ui| {
        ui.checkbox(&mut s.apollo.enabled, "List my games in Apollo, so Moonlight can start them");
        ui.label(theme::note(
            "Games that start on this PC, one per version, last played first, with their covers. Apollo's own apps are kept. Never changed while Apollo is streaming (it would end the stream). Signing in signs Apollo's web UI out in your browser.",
        ));
        ui.add_enabled_ui(s.apollo.enabled, |ui| {
            ui.checkbox(&mut s.apollo.favorites, "Only favorites");
            ui.horizontal(|ui| {
                ui.label("Web UI port");
                number(ui, &mut s.apollo.port, 1..=65535, "");
            });
            row(ui, "Username", |ui| field(ui, &mut s.apollo.user, "", false, 0.0));
            row(ui, "Password", |ui| field(ui, &mut s.apollo.password, "", true, 0.0));
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(s.apollo.enabled, egui::Button::new("Sync now")).clicked() {
                asks.push(Ask::ApolloSync);
            }
            if ui.button("Remove Gamut's games from Apollo").on_hover_text("Turns this off too").clicked() {
                asks.push(Ask::ApolloRemove);
            }
        });
        if !info.apollo.is_empty() {
            ui.label(theme::note(&info.apollo));
        }
    });
    gap(ui);
    theme::card(ui, "Save folder backups", |ui| {
        ui.checkbox(&mut s.saves.enabled, "Back up a game's save folder when it starts and when it exits");
        ui.label(theme::note("Only games with a save folder (Edit game → Installation, or Find). Restore from the game's More menu → Save backups…"));
        ui.add_enabled_ui(s.saves.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("Skip folders over");
                number(ui, &mut s.saves.max_mb, 1..=20_000, " MB");
                ui.add_space(12.0);
                ui.label("Keep");
                number(ui, &mut s.saves.keep, 1..=100, " per game");
            });
        });
    });
    gap(ui);
    theme::card(ui, "Screenshots", |ui| {
        check_not(ui, &mut s.no_screenshot_key, "F12 takes screenshots of non-Steam games (Steam games use Steam's key)");
        ui.add_enabled_ui(!s.no_screenshot_key, |ui| check_not(ui, &mut s.no_screenshot_sound, "Play a shutter sound when a screenshot is taken"));
    });
    gap(ui);
    theme::card(ui, "In-game overlay", |ui| {
        check_not(ui, &mut s.no_overlay, "Alt+G or PS/View + L1 opens the overlay over the running game");
        ui.label(theme::note("Session time, achievements, screenshots, notes, volume and close. The game keeps focus; clicks and keys on the overlay don't reach it. Not shown over exclusive fullscreen."));
    });
    gap(ui);
    theme::card(ui, "Appearance", |ui| {
        ui.label(theme::note("Edit theme.toml in any text editor; saved changes show right away."));
        ui.horizontal_wrapped(|ui| {
            let label = if info.own_theme { "Edit theme" } else { "Customize theme" };
            if ui.button(label).on_hover_text("Colors, corner radius, spacing, text size and fonts in theme.toml").clicked() {
                asks.push(Ask::EditTheme);
            }
            if info.own_theme && ui.button("Built-in theme").on_hover_text("Renames theme.toml to theme.toml.bak").clicked() {
                asks.push(Ask::BuiltInTheme);
            }
        });
    });
    gap(ui);
    theme::card(ui, "Files", |ui| {
        row(ui, "Data folder", |ui| _ = ui.add(egui::Label::new(&info.root).wrap()));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Open log").on_hover_text("What Gamut did this run, including errors").clicked() {
                asks.push(Ask::OpenLog);
            }
            if ui.button("Open data folder").clicked() {
                asks.push(Ask::OpenData);
            }
        });
    });
    gap(ui);
}

impl GamutApp {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(s) = self.settings.as_mut() else { return };
        self.key_checks.update(s, ctx);
        // Some of it is looked up on disk, so only for the tab that shows it.
        let ignored: Vec<String> = {
            let names = self.ignored_names.lock().unwrap();
            s.steam_collections_ignored.iter().map(|k| names.get(k).cloned().unwrap_or_else(|| k.clone())).collect()
        };
        let info = |shown: usize| Info {
            steam_id: (shown == 0).then(gamut_core::steam::steam_path).flatten().and_then(|p| gamut_core::steam::detect_steam_id(&p)).unwrap_or_default(),
            sk_dir: (shown == 2).then(|| gamut_core::specialk::install_dir("")).flatten().map(|p| p.display().to_string()),
            sk_update: self.workers.sk_update.lock().unwrap().clone(),
            sk_installing: self.workers.sk_installing.load(Ordering::Relaxed),
            reshade: (shown == 3).then(|| gamut_core::reshade::version(&self.workers.reshade_cache())).flatten(),
            reshade_latest: if shown == 3 { self.workers.reshade_latest() } else { Latest::default() },
            reshade_busy: self.workers.reshade_busy.load(Ordering::Relaxed),
            importing: self.workers.importing.1.load(Ordering::Relaxed) > 0,
            root: self.paths.root.display().to_string(),
            own_theme: shown == 6 && theme::file(&self.paths.root).exists(),
            ignored: ignored.clone(),
            apollo: self.workers.apollo_status.lock().unwrap().clone(),
        };
        let changed = *s != *self.cfg.read().unwrap();
        let (mut asks, mut restore, mut store, mut thumbs_gone, mut deck_ask) = (Vec::new(), None, None, false, None);
        let deck_busy = self.workers.deck_busy.load(Ordering::Relaxed);
        let checks = &self.key_checks;
        let dlss_view = (self.settings_tab == 4).then(|| crate::dlss_ui::View::new(&self.workers, &self.games));
        let mut dlss_asks = Vec::new();
        let (save, open) = frame(ctx, &mut self.settings_tab, changed, |ui, tab| match tab {
            0 => library(ui, s, &info(tab), checks, &mut asks),
            1 => {
                store = stores::tab(ui, s, &self.lib, &self.workers, &self.paths.root, &mut self.sign_in);
                deck_ask = super::deck::card(ui, &mut s.deck, &self.deck, deck_busy);
            }
            2 => special_k(ui, &mut s.specialk, &info(tab), &mut asks),
            3 => reshade(ui, &mut s.reshade, &info(tab), &mut asks),
            4 => {
                if let Some(v) = &dlss_view {
                    crate::dlss_ui::tab(ui, &mut s.dlss, v, &mut dlss_asks);
                }
            }
            5 => backups::tab(ui, &mut s.backup, &self.paths, &self.workers, &mut self.backup_list, &mut restore),
            _ => {
                general(ui, s, &info(tab), &mut asks);
                let backups = gamut_core::backup::dir(&self.paths, &s.backup);
                thumbs_gone = storage::section(ui, &mut self.storage, &self.paths, backups);
            }
        });
        let no_ach_sound = s.no_ach_sound;
        self.dlss_asks(dlss_asks);
        if thumbs_gone {
            self.thumbs.clear();
            self.small_thumbs.clear();
        }
        if restore.is_some() {
            self.confirm_restore = restore;
        }
        if let Some(a) = deck_ask {
            self.deck_ask(a);
        }
        match store {
            Some(stores::Ask::Review(st)) => self.workers.store_review(st),
            Some(stores::Ask::Several) => self.several = Some(stores::Several::new(&self.games)),
            None => {}
        }
        for ask in asks {
            match ask {
                Ask::Playnite => self.workers.playnite_preview(None),
                Ask::PlayniteFolder => {
                    if let Some(d) = rfd::FileDialog::new().set_title("Playnite folder").pick_folder() {
                        self.workers.playnite_preview(Some(d));
                    }
                }
                Ask::PlayniteDescriptions => self.workers.playnite_descriptions(None),
                Ask::PlayniteExtras => self.workers.playnite_extras(),
                Ask::PlayniteActivity => self.workers.playnite_activity(),
                Ask::PreviewPopup => crate::popup::show(crate::popup::preview(!no_ach_sound)),
                Ask::InstallSpecialK => self.workers.install_sk_update(),
                Ask::DownloadReShade => self.workers.reshade_download(true),
                Ask::EditTheme => {
                    let file: PathBuf = theme::file(&self.paths.root);
                    let made = if file.exists() { Ok(()) } else { std::fs::write(&file, theme::template()) };
                    if let Err(e) = made.and_then(|_| open::that_detached(&file)) {
                        log::warn!("theme file: {e}");
                    }
                }
                Ask::BuiltInTheme => {
                    let file = theme::file(&self.paths.root);
                    let _ = std::fs::rename(&file, file.with_extension("toml.bak"));
                }
                Ask::OpenLog => _ = open::that(crate::logging::path(&self.paths.root)),
                Ask::OpenData => _ = open::that(&self.paths.root),
                Ask::ApolloSync => self.save_apollo(None),
                // Off too, or the next background sync would add them again.
                Ask::ApolloRemove => self.save_apollo(Some(false)),
            }
        }
        if save {
            self.save_settings();
        } else if !open {
            self.settings = None;
        }
        if self.settings.is_none() {
            // Next open checks again.
            self.key_checks.reset();
        }
    }

    /// Saves the Apollo card at once (no Save needed), keeping other unsaved edits, then syncs, or removes when `on` is false.
    fn save_apollo(&mut self, on: Option<bool>) {
        let Some(s) = self.settings.as_mut() else { return };
        s.apollo.enabled = on.unwrap_or(s.apollo.enabled);
        self.settings_base.apollo = s.apollo.clone();
        let mut cfg = self.cfg.write().unwrap();
        if cfg.apollo != s.apollo {
            cfg.apollo = s.apollo.clone();
            if let Err(e) = cfg.save(&self.paths.config) {
                self.toasts.error(format!("Saving settings failed: {e:#}"));
            }
        }
        drop(cfg);
        let kick = if on == Some(false) { crate::apollo::Kick::Remove } else { crate::apollo::Kick::Sync };
        let _ = self.workers.apollo.send(kick);
    }

    /// Applies and closes the open settings.
    fn save_settings(&mut self) {
        let Some(edited) = self.settings.take() else { return };
        let base = std::mem::take(&mut self.settings_base);
        let new = Config::with_changes(&self.cfg.read().unwrap(), &base, &edited);
        let old = std::mem::replace(&mut *self.cfg.write().unwrap(), new.clone());
        gamut_core::dlsite::set_adult(new.dlsite_adult);
        if new.steam_collections_ignored != old.steam_collections_ignored {
            log::info!("Steam collections not synced: {:?} → {:?} (Settings)", old.steam_collections_ignored, new.steam_collections_ignored);
        }
        if let Err(e) = new.save(&self.paths.config) {
            self.toasts.error(format!("Saving settings failed: {e:#}"));
        }
        if new.apollo != old.apollo && new.apollo.enabled {
            let _ = self.workers.apollo.send(crate::apollo::Kick::Sync);
        }
        if new.start_with_windows != old.start_with_windows {
            if let Err(e) = crate::tray::set_autostart(new.start_with_windows) {
                self.toasts.error(format!("Couldn't change Start with Windows: {e:#}"));
            }
        }
        if new.steamgriddb_key != old.steamgriddb_key {
            let _ = self.lib.retry_missing_covers();
        }
        if (&new.igdb_client_id, &new.igdb_client_secret) != (&old.igdb_client_id, &old.igdb_client_secret) {
            self.workers.igdb_requeue();
        }
        self.workers.rescan();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Shape};

    const SCREENS: [Vec2; 5] = [vec2(720.0, 480.0), vec2(1137.0, 640.0), vec2(1280.0, 720.0), vec2(1422.0, 800.0), vec2(1920.0, 1080.0)];

    /// Made-up settings: nothing of this PC's.
    fn info(full: bool) -> Info {
        let update = gamut_core::specialk::update::Update { current: "26.1.2".into(), latest: "26.11.30".into(), notes: "Notes".into(), installer: String::new(), sha256: String::new() };
        Info {
            steam_id: "12345".into(),
            sk_dir: full.then(|| "D:\\Tools\\Special K".into()),
            sk_update: if full { Status::Available(update) } else { Status::Latest { current: "26.11.30".into(), channel: "Website".into() } },
            sk_installing: false,
            reshade: Some("6.5.1".into()),
            reshade_latest: if full { Latest::Version("6.10.0".into()) } else { Latest::Checking },
            reshade_busy: false,
            importing: !full,
            root: "C:\\Users\\Someone\\AppData\\Local\\Gamut\\a-very-long-folder-name-to-wrap\\with-another-one-in-it\\data".into(),
            own_theme: full,
            ignored: vec!["Made-up list".into()],
            apollo: if full { "12 games in Apollo (2 added)".into() } else { String::new() },
        }
    }

    fn body(ui: &mut Ui, s: &mut Config, tab: usize, full: bool) -> Vec<Ask> {
        let (info, mut asks) = (info(full), Vec::new());
        match tab {
            0 => library(ui, s, &info, &if full { KeyChecks::sample() } else { KeyChecks::default() }, &mut asks),
            1 => {
                stores::sample(ui, full);
                super::deck::sample(ui);
            }
            2 => special_k(ui, &mut s.specialk, &info, &mut asks),
            3 => reshade(ui, &mut s.reshade, &info, &mut asks),
            4 => crate::dlss_ui::tab(ui, &mut s.dlss, &crate::dlss_ui::sample(full), &mut Vec::new()),
            5 => backups::sample(ui, full),
            _ => {
                general(ui, s, &info, &mut asks);
                storage::sample(ui);
            }
        }
        asks
    }

    struct Run {
        ctx: egui::Context,
        s: Config,
        tab: usize,
        full: bool,
        screen: Vec2,
        time: f64,
        out: (bool, bool),
        asks: Vec<Ask>,
        shapes: Vec<egui::epaint::ClippedShape>,
    }

    impl Run {
        fn new(tab: usize, full: bool, screen: Vec2) -> Run {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let s = Config { steam_collections_ignored: vec!["One".into()], ..Default::default() };
            let mut run = Run { ctx, s, tab, full, screen, time: 0.0, out: (false, true), asks: Vec::new(), shapes: Vec::new() };
            (0..5).for_each(|_| run.frame(Vec::new()));
            run
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.3;
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.screen)), time: Some(self.time), events, focused: true, ..Default::default() };
            let (s, tab, full, out, asks) = (&mut self.s, &mut self.tab, self.full, &mut self.out, &mut self.asks);
            let mut output = self.ctx.run_ui(input, |ui| *out = frame(ui.ctx(), tab, full, |ui, t| asks.extend(body(ui, s, t, full))));
            output.textures_delta.clear();
            self.shapes = output.shapes;
        }

        fn rect(&self) -> Rect {
            self.ctx.memory(|m| m.area_rect(egui::Id::unique("Settings"))).unwrap()
        }

        fn texts(&self) -> Vec<(String, Rect)> {
            let text = |c: &egui::epaint::ClippedShape| match &c.shape {
                Shape::Text(t) if !t.galley.text().trim().is_empty() => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
                _ => None,
            };
            self.shapes.iter().filter_map(text).collect()
        }

        fn click(&mut self, text: &str) {
            let pos = self.texts().iter().find(|t| t.0 == text).unwrap_or_else(|| panic!("no {text}")).1.center();
            self.frame(vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
        }

        fn key(&mut self, key: Key) {
            let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            self.frame(vec![event(true), event(false)]);
        }
    }

    #[test]
    fn syncing_deleted_collections_again_asks_first() {
        let _colors = theme::COLORS.read();
        for (answer, left) in [("Keep them deleted", 1), ("Sync again", 0)] {
            let mut run = Run::new(0, true, vec2(1920.0, 4000.0));
            assert!(run.texts().iter().any(|t| t.0.contains("not synced: Made-up list")));
            run.click("Sync them again…");
            run.frame(Vec::new());
            assert_eq!(run.s.steam_collections_ignored.len(), 1, "only asks");
            run.click(answer);
            run.frame(Vec::new());
            assert_eq!(run.s.steam_collections_ignored.len(), left, "{answer}");
        }
    }

    #[test]
    fn reshade_offers_only_newer_versions() {
        let _colors = theme::COLORS.read();
        let found = |v: &str| Latest::Version(v.into());
        for (have, latest, busy, want) in [
            (Some("6.9.0"), found("6.10.0"), false, ["ReShade 6.10.0 is available (you have 6.9.0).", "Download 6.10.0"]),
            (Some("6.10.0"), found("6.10.0"), false, ["ReShade 6.10.0 is up to date.", "Download again"]),
            (Some("6.10.0"), Latest::Checking, false, ["Downloaded: ReShade 6.10.0", "Download again"]),
            (Some("6.10.0"), Latest::Failed, true, ["Couldn't check for a newer version.", "Downloading…"]),
            (None, found("6.10.0"), false, ["Not downloaded yet (happens on first use).", "Download"]),
        ] {
            let info = Info { reshade: have.map(str::to_string), reshade_latest: latest, reshade_busy: busy, ..info(true) };
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| reshade(ui, &mut Default::default(), &info, &mut Vec::new()));
                out.textures_delta.clear();
                texts = out.shapes.iter().filter_map(|c| match &c.shape {
                    Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                }).collect();
            }
            for w in want {
                assert!(texts.iter().any(|t| t == w), "no {w} in {texts:?}");
            }
        }
    }

    #[test]
    fn every_tab_fits() {
        let _colors = theme::COLORS.read();
        for screen in SCREENS {
            for (tab, full) in (0..TABS.len()).flat_map(|t| [(t, false), (t, true)]) {
                let mut run = Run::new(tab, full, screen);
                let (rect, size) = (run.rect(), popup_size(screen));
                let at = format!("{} in {screen:?}, {full}", TABS[tab]);
                // With its outline.
                assert!((rect.size() - size - Vec2::splat(2.0)).length() < 0.3, "{at}: {rect:?}");
                assert!(Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(rect), "{at}: {rect:?}");
                // Down to the end of the tab.
                run.frame(vec![Event::PointerMoved(rect.center())]);
                for _ in 0..40 {
                    let delta = vec2(0.0, -150.0);
                    run.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() }]);
                    let texts = run.texts();
                    for (text, r) in &texts {
                        let body = r.top() > rect.top() + 110.0 && r.bottom() < rect.bottom() - FOOTER;
                        let room = if body { PAD + 8.0 } else { PAD - 2.0 };
                        assert!(r.left() >= rect.left() + room && r.right() <= rect.right() - room, "{at}: {text} {r:?} in {rect:?}");
                    }
                    for c in &run.shapes {
                        // Not shadows, the dimmed background, the popup, its footer or the scroll bar.
                        if let Shape::Rect(s) = &c.shape && s.blur_width == 0.0 && (16.0..size.x - 2.0).contains(&s.rect.width()) {
                            assert!(s.rect.left() >= rect.left() + PAD - 1.0 && s.rect.right() <= rect.right() - PAD + 3.0, "{at}: {s:?} in {rect:?}");
                        }
                    }
                    let shown = |text: &str| texts.iter().any(|(t, r)| t == text && rect.contains_rect(*r));
                    assert!(shown("Save") && shown("Cancel") && TABS.iter().all(|t| shown(t)), "{at}");
                    assert_eq!(shown("Unsaved changes"), full, "{at}");
                }
                assert_eq!(run.asks, []);
            }
        }
    }

    #[test]
    fn buttons_and_keys() {
        let _colors = theme::COLORS.read();
        let new = || Run::new(0, true, vec2(1280.0, 720.0));
        let mut run = new();
        // The first Tab lands on the tabs, which Right and Enter change.
        run.key(Key::Tab);
        run.frame(Vec::new());
        let focused = run.ctx.memory(|m| m.focused()).and_then(|id| run.ctx.read_response(id)).unwrap().rect;
        let first = run.texts().into_iter().find(|t| t.0 == "Library").unwrap().1;
        assert!(focused.contains_rect(first), "{focused:?} {first:?}");
        run.key(Key::ArrowRight);
        run.frame(Vec::new());
        run.key(Key::Enter);
        assert_eq!((run.tab, run.out), (1, (false, true)));
        for (text, out) in [("Save", (true, true)), ("Cancel", (false, false))] {
            let mut run = new();
            run.click(text);
            assert_eq!(run.out, out, "{text}");
        }
        let mut run = new();
        run.key(Key::Escape);
        assert_eq!(run.out, (false, false));
        let mut run = new();
        let pos = egui::pos2(5.0, 5.0);
        run.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            run.frame(vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
        }
        assert_eq!(run.out, (false, false));
        let mut run = new();
        run.click("General");
        run.frame(Vec::new());
        assert!(!run.s.quit_on_close);
        run.click("Closing the window keeps Gamut in the tray");
        assert!(run.s.quit_on_close);
        run.click("Closing the window keeps Gamut in the tray");
        assert!(!run.s.quit_on_close && run.s.start_with_windows == Config::default().start_with_windows);
        run.click("Minimize Gamut");
        assert_eq!(run.s.after_launch, "minimize");
        run.frame(Vec::new());
        assert!(!run.s.stay_away);
        run.click("Bring Gamut back when the game exits");
        assert!(run.s.stay_away);
        let wheel = |y| Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() };
        run.frame(vec![Event::PointerMoved(run.rect().center()), wheel(-500.0)]);
        (0..5).for_each(|_| run.frame(Vec::new()));
        run.click("Add program");
        run.frame(Vec::new());
        run.click("Add program");
        run.frame(Vec::new());
        assert_eq!(run.s.tools.len(), 2);
        run.click("Remove");
        assert_eq!(run.s.tools.len(), 1);
        run.frame(vec![Event::PointerMoved(run.rect().center()), wheel(-2000.0)]);
        (0..5).for_each(|_| run.frame(Vec::new()));
        run.click("Built-in theme");
        assert_eq!(run.asks, [Ask::BuiltInTheme]);
    }
}
