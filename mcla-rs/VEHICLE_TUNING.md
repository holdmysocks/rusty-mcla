# Per-car physics tuning (`.r50`)

Each vehicle reads its simulation tuning from a single binary RAGE resource file with the `.r50` extension inside `resources/vehicle/<car>/` (for example `resources/vehicle/vp_nsn_gtr_08/<hash>.r50`). The filename stem inside the car folder is free; the game scans the folder by extension.

## File container

`load_resource_file` accepts either:
- **Cache wrapper (`MCLR`)**: 16-byte little-endian header (`b"MCLR"`, `rtype: u32`, `flags: u32`, `virtual_size: u32`) followed by the raw big-endian resource body.
- **Raw RSC resource**: parsed directly by `mcla_formats::rsc::Resource::parse`.

Inside the resource body, all integers, floats, and pointers are **big-endian**. Virtual pointers encode `0x50000000 | offset`. The root object holds a null-terminated pointer array starting at `+0x50` pointing to each tuning component.

## Cut GT-R (`vp_nsn_gtr_08`) tuning resolution

On the disc, `vp_nsn_gtr_08`'s `.r50` is an unfilled placeholder template, so the port normally borrows `vp_aud_r8_08`'s `.r50`. When a finished GT-R tune is provided, the port uses it instead:

1. Loaded mod overlays at `resources/vehicle/vp_nsn_gtr_08/*.r50` (checked first, sorted by path).
2. Data folder files at `resources/vehicle/vp_nsn_gtr_08/*.r50` (sorted by path).
3. Fallback to `vp_aud_r8_08`'s `.r50` only when no non-template `.r50` is found.

Both `load_car` (player simulation, `VehTune`, `VehMods`) and `load_aitunes` (AI tuning) use this same selection logic. The garage camera file (`vp_nsn_gtr_08.garage`) still merges `vp_aud_r8_08`'s missing camera/menu lines underneath regardless of `.r50`.

Other mod cars declaring `donors.tune` in `mod.toml` keep the existing rule: the donor wins over an own `.r50`.

## Template detection criteria

A `.r50` is treated as an unfilled template (triggering fallback to `vp_aud_r8_08` for the cut GT-R) if **any** of the following hold:
- `SimTunes::parse` fails (missing `vehSim` or `vehGyro`, `mass <= 50`, `wheel_front.radius <= 0.05`, `wheel_front.static_fric <= 0.1`, `max_rpm <= 500`, or `gears < 3`).
- `vehSim` base `size` (`+64`, `+68`, `+72`) has any component `<= 0.0`.
- `vehSim` base `inertia` (`+80`, `+84`, `+88`) has any component `<= 0.0`.
- `VehTune::parse` succeeds and has 2+ forward gears all equal to `4.0` (within `1e-4`).

If a custom GT-R `.r50` passes these checks but leaves `vehModel` `FenderEdge` at `0`, the tune is still accepted and a warning is logged (wheel `half_track` falls back to the model's wheel positions).

## Key component offsets (big-endian)

Each named component starts with `{vtable, name_ptr, type_ptr, ...}` where `name_ptr` ends in `_base` or `_mods` for the stock and fully upgraded sets (blended at runtime by part stages).

| Component / Block | Offset | Field | Type / Units |
|---|---|---|---|
| `vehSim` | `+48`, `+52`, `+56` | `com_x`, `com_y`, `com_z` | `f32` (m, center of mass) |
| `vehSim` | `+64`, `+68`, `+72` | `size_x`, `size_y`, `size_z` | `f32` (m, body dimensions; must be `> 0`) |
| `vehSim` | `+80`, `+84`, `+88` | `inertia_x`, `inertia_y`, `inertia_z` | `f32` (body inertia; must be `> 0`) |
| `vehSim` | `+112` | `mass` | `f32` (kg) |
| `vehSim` | `+132` | `drivetrain_type` | `u32` (`0` = RWD, `1` = FWD, `2` = AWD) |
| `vehSim` | `+136` / `+140` | `wheel_front` / `wheel_back` ptr | ptr to `vehWheelTune` |
| `vehSim` | `+144` | `engine` ptr | ptr to `vehEngineTune` |
| `vehSim` | `+148` | `trans` ptr | ptr to `vehTransTune` |
| `vehSim` | `+168` | `aero` ptr | ptr to `mcCarAeroTune` |
| `vehWheelTune` | `+4`, `+8` | `radius`, `width` | `f32` (m; overwritten by `.xcc` fit at spawn) |
| `vehWheelTune` | `+40` | `steering_limit` | `f32` (rad) |
| `vehWheelTune` | `+60`, `+64` | `brake_coef`, `handbrake_coef` | `f32` |
| `vehWheelTune` | `+112`, `+116`, `+120` | `optimum_slip`, `static_fric`, `sliding_fric` | `f32` (tyre grip) |
| `vehEngineTune` | `+0`, `+4` | `inertia`, `max_hp` | `f32` (hp) |
| `vehEngineTune` | `+8`, `+12`, `+16` | `idle_rpm`, `opt_rpm`, `max_rpm` | `f32` (RPM) |
| `vehEngineTune` | `+52` | torque node count | `u32` (`<= 11`) |
| `vehEngineTune` | `+56`, `+100` | torque / idle torque tables | `11 x i32` each |
| `vehTransTune` | `+0` | `gears` | `u32` (incl. reverse & neutral) |
| `vehTransTune` | `+4`, `+8`, `+12` | `rev_gear_mph`, `low_gear_mph`, `high_gear_mph` | `f32` (mph) |
| `mcCarAeroTune` | `+68`, `+88`, `+92` | `down`, `drag_min`, `drag_max` | `f32` |
| `vehModel` | `+88..+100` | `fender_edge` (front stock/wide, rear stock/wide) | `4 x f32` (m) |
| `vehModel` | `+56`, `+72`, `+104` | `fender_height`, `fender_width`, `fender_floor` | `4 x f32` each (garage wheel limits) |
| Unnamed `VehTune` (x2) | `+0`, `+12`, `+32`, `+44`, `+48..` | `top_speed` (m/s), `brake_decel` (ft/s^2), `rpm_scale`, `reverse`, forward gears | `f32` (0-terminated gears; do not leave all `4.0`) |
| Unnamed `AiTune` (x2) | `+0..+19` + tables | `aivVehicleTuning` (2195 floats: speed, curvatures, accel/decel, steer) | `f32` |

`vehGyro` is also required by `SimTunes::parse`.

**Note on wheels:** At car spawn, `SimTunes::fit` overwrites `wheel_*.radius`, `wheel_*.width`, and `wheel_*.suspension_offset` from the car's `.xcc` set-up file (ride height, tyre width, rim size, profile, wide body flag).

## Full schema and parsers

- `data/tune_schema.txt` — registered reflection member names and offsets.
- `crates/formats/src/rage/simtune.rs` — `SimTunes` / `SimTune` parser and blend logic.
- `crates/formats/src/rage/vehtune.rs` — `VehTune` parser (top speed, gear ratios, brake decel).
- `crates/formats/src/rage/aitune.rs` — `AiTunes` parser (AI driving curves).
- `crates/game/src/tunebuild.rs` — `VehMods` upgrade-stage table parser and tune builder.
