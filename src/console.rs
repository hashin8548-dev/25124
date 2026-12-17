use std::collections::VecDeque;

use bevy::{
    input::{ButtonState, keyboard::KeyboardInput},
    prelude::*,
};

use crate::{config::RuntimeConfig, engine::AppMode, environment::EnvironmentClock, ui::MenuState};

const MAX_CONSOLE_LINES: usize = 12;
const MIN_TICKRATE_HZ: f64 = 10.0;
const MAX_TICKRATE_HZ: f64 = 240.0;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ConsoleInputSet;

#[derive(Resource, Default)]
pub(crate) struct ConsoleState {
    pub(crate) open: bool,
    pub(crate) suppress_menu_escape: bool,
    input: String,
    output: VecDeque<String>,
}

#[derive(Component)]
struct ConsoleRoot;

#[derive(Component)]
struct ConsoleOutput;

#[derive(Component)]
struct ConsoleInput;

pub struct ConsolePlugin;

impl Plugin for ConsolePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ConsoleState>()
            .configure_sets(
                Update,
                ConsoleInputSet
                    .before(crate::camera::CameraUpdateSet)
                    .before(crate::blocks::BlockUpdateSet),
            )
            .add_systems(Startup, setup_console)
            .add_systems(
                Update,
                (
                    handle_console_keyboard.in_set(ConsoleInputSet),
                    sync_console_ui,
                )
                    .chain(),
            );
    }
}

fn setup_console(mut commands: Commands) {
    commands
        .spawn((
            ConsoleRoot,
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(24.0),
                bottom: Val::Px(24.0),
                width: Val::Percent(86.0),
                max_width: Val::Px(1080.0),
                height: Val::Px(270.0),
                padding: UiRect::all(Val::Px(14.0)),
                border: UiRect::all(Val::Px(1.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.015, 0.022, 0.03, 0.94)),
            BorderColor::all(Color::srgba(0.30, 0.42, 0.48, 0.9)),
            ZIndex(100),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new("COMMAND CONSOLE  /  /help for commands  /  ENTER submit  /  ESC close"),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::srgb(0.48, 0.84, 0.78)),
            ));
            panel.spawn((
                ConsoleOutput,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::srgb(0.86, 0.89, 0.91)),
                Node {
                    flex_grow: 1.0,
                    width: Val::Percent(100.0),
                    ..default()
                },
            ));
            panel.spawn((
                ConsoleInput,
                Text::new("> "),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..default()
                },
                TextColor(Color::srgb(0.96, 0.96, 0.96)),
                Node {
                    width: Val::Percent(100.0),
                    min_height: Val::Px(24.0),
                    ..default()
                },
            ));
        });
}

fn push_output(state: &mut ConsoleState, line: impl Into<String>) {
    state.output.push_back(line.into());
    while state.output.len() > MAX_CONSOLE_LINES {
        state.output.pop_front();
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_console_keyboard(
    mut keyboard: MessageReader<KeyboardInput>,
    mode: Res<State<AppMode>>,
    menu: Res<MenuState>,
    mut state: ResMut<ConsoleState>,
    config: Res<RuntimeConfig>,
    mut clock: ResMut<EnvironmentClock>,
    mut fixed_time: ResMut<Time<Fixed>>,
) {
    for event in keyboard.read() {
        if event.state != ButtonState::Pressed || *mode.get() != AppMode::Simulation || menu.visible
        {
            continue;
        }

        if !state.open {
            if event.key_code == KeyCode::Enter || event.key_code == KeyCode::NumpadEnter {
                state.open = true;
                state.suppress_menu_escape = false;
                state.input.clear();
                push_output(
                    &mut state,
                    "Type /help. Time and physics tick rate are editable here.",
                );
            }
            continue;
        }

        match event.key_code {
            KeyCode::Escape => {
                state.open = false;
                state.input.clear();
                state.suppress_menu_escape = true;
            }
            KeyCode::Enter | KeyCode::NumpadEnter if !event.repeat => {
                let command = state.input.trim().to_owned();
                state.input.clear();
                if !command.is_empty() {
                    push_output(&mut state, format!("> {command}"));
                    let result = execute_command(&command, &config, &mut clock, &mut fixed_time);
                    push_output(&mut state, result);
                }
            }
            KeyCode::Backspace => {
                state.input.pop();
            }
            _ => {
                if let Some(text) = &event.text {
                    for character in text.chars().filter(|character| !character.is_control()) {
                        state.input.push(character);
                    }
                }
            }
        }
    }
}

fn execute_command(
    input: &str,
    config: &RuntimeConfig,
    clock: &mut EnvironmentClock,
    fixed_time: &mut Time<Fixed>,
) -> String {
    if !input.starts_with('/') {
        return "Commands must start with '/'. Use /help.".to_owned();
    }

    let mut arguments = input[1..].split_whitespace();
    match arguments
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "help" => {
            "/time query | /time set HH:MM\n/tickrate query | /tickrate set HZ | /tickrate reset"
                .to_owned()
        }
        "time" => execute_time_command(arguments, clock),
        "tickrate" => execute_tickrate_command(arguments, config, fixed_time),
        "" => "Empty command. Use /help.".to_owned(),
        command => format!("Unknown command '/{command}'. Use /help."),
    }
}

fn execute_time_command<'a>(
    mut arguments: impl Iterator<Item = &'a str>,
    clock: &mut EnvironmentClock,
) -> String {
    match (arguments.next(), arguments.next(), arguments.next()) {
        (None, None, None) | (Some("query"), None, None) => {
            format!("World time: {}", format_world_time(clock))
        }
        (Some("set"), Some(value), None) => {
            let Some((hours, minutes)) = value.split_once(':') else {
                return "Usage: /time set HH:MM".to_owned();
            };
            let (Ok(hours), Ok(minutes)) = (hours.parse::<u8>(), minutes.parse::<u8>()) else {
                return "Time must be a valid 24-hour HH:MM value.".to_owned();
            };
            if !clock.set_local_time(hours, minutes) {
                return "Time must be between 00:00 and 23:59.".to_owned();
            }
            format!("World time set to {}.", format_world_time(clock))
        }
        _ => "Usage: /time query | /time set HH:MM".to_owned(),
    }
}

fn format_world_time(clock: &EnvironmentClock) -> String {
    let total_minutes = ((clock.local_hour() + 6.0).rem_euclid(24.0) * 60.0).round() as u32;
    format!("{:02}:{:02}", (total_minutes / 60) % 24, total_minutes % 60)
}

fn execute_tickrate_command<'a>(
    mut arguments: impl Iterator<Item = &'a str>,
    config: &RuntimeConfig,
    fixed_time: &mut Time<Fixed>,
) -> String {
    match (arguments.next(), arguments.next(), arguments.next()) {
        (None, None, None) | (Some("query"), None, None) => format!(
            "Physics tick rate: {:.1} Hz",
            1.0 / fixed_time.timestep().as_secs_f64()
        ),
        (Some("reset"), None, None) => {
            let hz = config.engine.physics.fixed_hz;
            fixed_time.set_timestep_hz(hz);
            format!("Physics tick rate reset to {hz:.1} Hz.")
        }
        (Some("set"), Some(value), None) => {
            let Ok(hz) = value.parse::<f64>() else {
                return "Usage: /tickrate set HZ (10-240)".to_owned();
            };
            if !hz.is_finite() || !(MIN_TICKRATE_HZ..=MAX_TICKRATE_HZ).contains(&hz) {
                return "Tick rate must be between 10 and 240 Hz.".to_owned();
            }
            fixed_time.set_timestep_hz(hz);
            format!("Physics tick rate set to {hz:.1} Hz.")
        }
        _ => "Usage: /tickrate query | /tickrate set HZ | /tickrate reset".to_owned(),
    }
}

fn sync_console_ui(
    state: Res<ConsoleState>,
    mut roots: Query<&mut Visibility, With<ConsoleRoot>>,
    mut outputs: Query<&mut Text, (With<ConsoleOutput>, Without<ConsoleInput>)>,
    mut inputs: Query<&mut Text, (With<ConsoleInput>, Without<ConsoleOutput>)>,
) {
    if !state.is_changed() {
        return;
    }

    for mut visibility in &mut roots {
        visibility.set_if_neq(if state.open {
            Visibility::Visible
        } else {
            Visibility::Hidden
        });
    }

    let output = state.output.iter().cloned().collect::<Vec<_>>().join("\n");
    for mut text in &mut outputs {
        text.0.clone_from(&output);
    }
    let input = format!("> {}_", state.input);
    for mut text in &mut inputs {
        text.0.clone_from(&input);
    }
}
