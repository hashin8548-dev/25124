use std::collections::VecDeque;

use bevy::{
    input::{ButtonState, keyboard::KeyboardInput},
    prelude::*,
};

use crate::{
    blocks::{BlockParcel, BlockWorld},
    config::RuntimeConfig,
    engine::AppMode,
    environment::EnvironmentClock,
    grid::GridSpec,
    ui::MenuState,
};

const MAX_CONSOLE_LINES: usize = 12;
const MIN_TICKRATE_HZ: f64 = 10.0;
const MAX_TICKRATE_HZ: f64 = 240.0;
const MAX_FILL_LAYERS: u32 = 256;
const MAX_FILL_WORLD_COORDINATE_M: i64 = 1_000_000;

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
    grid: Res<GridSpec>,
    mut clock: ResMut<EnvironmentClock>,
    mut fixed_time: ResMut<Time<Fixed>>,
    mut block_world: ResMut<BlockWorld>,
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
                    "Type /help. Time, terrain fill, and physics tick rate are editable here.",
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
                    let result = execute_command(
                        &command,
                        &config,
                        *grid,
                        &mut clock,
                        &mut fixed_time,
                        &mut block_world,
                    );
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
    grid: GridSpec,
    clock: &mut EnvironmentClock,
    fixed_time: &mut Time<Fixed>,
    block_world: &mut BlockWorld,
) -> String {
    if !input.starts_with('/') {
        return "Commands must start with '/'. Use /help.".to_owned();
    }

    let mut arguments = input[1..].split_whitespace();
    match arguments.next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "help" => {
            "/time query | /time set HH:MM\n/tickrate query | /tickrate set HZ | /tickrate reset\n/fill X1 Z1 X2 Z2 BLOCK [LAYERS]\nFill uses inclusive integer world metres and writes stacked surface columns (not arbitrary 3D Y volumes); maximum 65,536 columns and 256 layers.".to_owned()
        }
        "time" => execute_time_command(arguments, clock),
        "tickrate" => execute_tickrate_command(arguments, config, fixed_time),
        "fill" => execute_fill_command(arguments, config, grid, block_world),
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

fn execute_fill_command<'a>(
    mut arguments: impl Iterator<Item = &'a str>,
    config: &RuntimeConfig,
    grid: GridSpec,
    block_world: &mut BlockWorld,
) -> String {
    let (Some(x1), Some(z1), Some(x2), Some(z2), Some(block_id)) = (
        arguments.next(),
        arguments.next(),
        arguments.next(),
        arguments.next(),
        arguments.next(),
    ) else {
        return "Usage: /fill X1 Z1 X2 Z2 BLOCK [LAYERS]".to_owned();
    };
    let (Ok(x1), Ok(z1), Ok(x2), Ok(z2)) = (
        x1.parse::<i64>(),
        z1.parse::<i64>(),
        x2.parse::<i64>(),
        z2.parse::<i64>(),
    ) else {
        return "Fill coordinates must be integers in world metres.".to_owned();
    };
    let layers = match arguments.next() {
        None => 1,
        Some(value) => match value.parse::<u32>() {
            Ok(layers) if (1..=MAX_FILL_LAYERS).contains(&layers) => layers,
            _ => return "Fill layers must be between 1 and 256.".to_owned(),
        },
    };
    if arguments.next().is_some() {
        return "Usage: /fill X1 Z1 X2 Z2 BLOCK [LAYERS]".to_owned();
    }

    if config.world.generation.is_none() {
        return "Fill is available in natural-terrain worlds; this world has no terrain heightfield.".to_owned();
    }
    let block_id = block_id.to_ascii_lowercase();
    let Some(definition) = config.blocks.blocks.get(&block_id) else {
        return format!("Unknown block '{block_id}'. Check data/blocks.json.");
    };
    let min_x = x1.min(x2);
    let max_x = x1.max(x2);
    let min_z = z1.min(z2);
    let max_z = z1.max(z2);
    let Ok((min_cell_x, max_cell_x)) = world_metre_range_to_cells(
        min_x,
        max_x,
        grid.origin_absolute_world_units().x,
        grid.cell_size_world_units(),
    ) else {
        return "Fill X coordinates are outside the supported world-grid range.".to_owned();
    };
    let Ok((min_cell_z, max_cell_z)) = world_metre_range_to_cells(
        min_z,
        max_z,
        grid.origin_absolute_world_units().z,
        grid.cell_size_world_units(),
    ) else {
        return "Fill Z coordinates are outside the supported world-grid range.".to_owned();
    };

    let mass_units = f64::from(definition.mass_per_placement) * f64::from(layers);
    let parcel = BlockParcel {
        block_id: block_id.clone(),
        mass_units,
    };
    match block_world.fill_rectangle((min_cell_x, min_cell_z), (max_cell_x, max_cell_z), &parcel) {
        Ok(columns) => {
            format!("Filled {columns} surface columns with {block_id} ({layers} layer(s) each).")
        }
        Err(error) => format!("Fill failed: {error}"),
    }
}

fn world_metre_range_to_cells(
    minimum_m: i64,
    maximum_m: i64,
    origin_m: f64,
    cell_size_m: f64,
) -> Result<(i64, i64), String> {
    if minimum_m > maximum_m
        || minimum_m < -MAX_FILL_WORLD_COORDINATE_M
        || maximum_m > MAX_FILL_WORLD_COORDINATE_M
        || !origin_m.is_finite()
        || !cell_size_m.is_finite()
        || cell_size_m <= 0.0
    {
        return Err("invalid world-metre range or grid".to_owned());
    }

    let minimum_cell = ((minimum_m as f64 - origin_m) / cell_size_m).floor();
    let maximum_exclusive_cell = (((maximum_m as f64 + 1.0) - origin_m) / cell_size_m).ceil();
    let maximum_cell = maximum_exclusive_cell - 1.0;
    const I64_MAX_EXCLUSIVE_AS_F64: f64 = 9_223_372_036_854_775_808.0;
    let valid_cell = |value: f64| {
        value.is_finite() && (i64::MIN as f64..I64_MAX_EXCLUSIVE_AS_F64).contains(&value)
    };
    if !valid_cell(minimum_cell) || !valid_cell(maximum_cell) {
        return Err("world-metre range exceeds grid-coordinate precision".to_owned());
    }

    Ok((minimum_cell as i64, maximum_cell as i64))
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

#[cfg(test)]
mod tests {
    use super::world_metre_range_to_cells;

    #[test]
    fn metre_fill_bounds_support_arbitrary_configured_cell_sizes() {
        assert_eq!(world_metre_range_to_cells(0, 0, 0.0, 0.25), Ok((0, 3)));
        assert_eq!(world_metre_range_to_cells(-1, 0, 0.0, 0.25), Ok((-4, 3)));
        assert_eq!(world_metre_range_to_cells(1, 2, 0.5, 0.25), Ok((2, 9)));
    }

    #[test]
    fn metre_fill_bounds_match_the_one_metre_natural_terrain_grid() {
        assert_eq!(world_metre_range_to_cells(0, 0, 0.0, 1.0), Ok((0, 0)));
        assert_eq!(world_metre_range_to_cells(-1, 0, 0.0, 1.0), Ok((-1, 0)));
        assert_eq!(world_metre_range_to_cells(1, 2, 0.0, 1.0), Ok((1, 2)));
    }

    #[test]
    fn metre_fill_bounds_reject_excessive_world_coordinates() {
        assert!(world_metre_range_to_cells(-1_000_001, 0, 0.0, 0.25).is_err());
        assert!(world_metre_range_to_cells(0, 1_000_001, 0.0, 0.25).is_err());
    }
}
