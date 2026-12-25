//! Loads a player/traffic car from `resources/vehicle/<name>/`:
//! the main `.r83` supplies the shader group + textures, every `.r63` is a body
//! part. Parts carry their names internally (e.g. "hood0"/"hd00_stk"), so the
//! stock configuration is assembled from the parts marked `_stk` plus the always-on
//! base parts.

use crate::assets::{load_resource_file, Assets};
use anyhow::{Context, Result};
use glam::Vec3;
use hashbrown::HashMap;
use mcla_formats::rage::drawable::Shader;
use mcla_formats::rage::geometry::Mesh;
use mcla_formats::rage::scan::Drawable;
use mcla_formats::rage::skeleton::Skeleton;
use mcla_formats::rage::texture::Texture;
use glam::Mat4;
use mcla_formats::rage::{Dictionary, Rd};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

pub struct CarPart {
    pub file: PathBuf,
    pub names: Vec<String>,
    pub primary: String,
    pub stock: bool,
    pub meshes: Vec<(Mesh, u16)>,
    /// per-mesh bone transform inside the fragment (from the fragment's own skeleton)
    pub mesh_bone: Vec<Mat4>,
    /// per-mesh tag of that bone (the window glass rides on `win_l_anim` / `win_r_anim`)
    pub mesh_tag: Vec<u16>,
    /// per-mesh: the index i of a `wheel_<i>` bone it rides on (a traffic model's own wheels; the
    /// original finds them by that name, F-19769 - their tags differ between models)
    pub mesh_wheel: Vec<Option<usize>>,
    pub tris: usize,
    pub min: Vec3,
    pub max: Vec3,
    /// placement in car space (identity for parts modelled in car space)
    pub transform: Mat4,
    pub placed: bool,
    /// this is the vehicle's base fragment (body + car skeleton)
    pub is_base: bool,
    pub bones: usize,
    /// part file borrowed from the parent car (its shader indices refer to `shaders_parent`)
    pub from_parent: bool,
    /// the exhaust outlets of the part's own skeleton (`exh_primary0`, `exh_secondary0`: rear
    /// bumpers, the wide body), in the part's space
    pub sockets: Vec<(String, Mat4)>,
    /// the part file's own skeleton, as parsed here (the glow places - vehicles.rs `load_model_cfg`, which had parsed
    /// the file again at every build: docs/PERFORMANCE.md 2026-10-27 (14))
    pub skeleton: Option<std::sync::Arc<Skeleton>>,
    /// the part's matrix index (word +52 of the fragment's root): the bone of the car's skeleton whose global
    /// the part's instance hangs on (F-14987); -1 or out of range = none
    pub matrix_index: u32,
}

pub struct CarAsset {
    pub name: String,
    pub shaders: Vec<Shader>,
    /// shader group of the parent car (for parts merged into a "_dub" edition)
    pub shaders_parent: Vec<Shader>,
    pub textures: HashMap<u32, Texture>,
    pub parts: Vec<CarPart>,
    /// the lower LOD base fragments taken out of `parts` (LOD 1, then LOD 2: fewer triangles last); a traffic
    /// model draws them by distance (vehicles.rs `Vehicles::pick_lods`)
    pub lod_parts: Vec<CarPart>,
    pub min: Vec3,
    pub max: Vec3,
    pub skeleton: Option<Skeleton>,
    pub hubs: Option<[Vec3; 4]>,
    /// motorcycle: two wheels on the centre line
    pub bike: bool,
    /// a motorcycle's first suspension bone as the bike gyro's reverse drive leans on it (F-70909 makes the
    /// vehSuspension objects from the bones "arm", "shock", "guide" + fl / fr / rl / rr + "0"; the first one made)
    pub susp_lever: Option<crate::physics::vehsim::SuspLever>,
    /// the suspension bones the model's set-up F-13644 finds (FindBone F-59267: the base skeleton first, then the parts'),
    /// by holder (`susp_parts::SUSP_BONES`): the bone's local matrix and its global with the model at identity (the
    /// part's placement times the bone's world in its file), rows - the car builder's vehSuspension parts (F-70909)
    pub susp_bones: Vec<(usize, [[f32; 4]; 4], [[f32; 4]; 4])>,
    /// per-car tuning (mass, dimensions, drivetrain, gears, torque curve, top speed)
    pub tune: Option<mcla_formats::rage::vehtune::VehTune>,
    /// the simulation tuning (base and fully upgraded)
    pub simtune: Option<std::sync::Arc<mcla_formats::rage::simtune::SimTunes>>,
    /// the wheels of the car's own set-up (`resources/vehicle/configs/<name>.xcc`), already
    /// written into `simtune`
    pub fit: Option<mcla_formats::rage::simtune::WheelFit>,
    /// the car's upgrade table (the `vehMods` root object of its `.r50`; F-55728's weights)
    pub vehmods: Option<std::sync::Arc<crate::tunebuild::VehMods>>,
    /// what the computer drivers know of the car (stock and fully upgraded)
    pub aitune: Option<std::sync::Arc<mcla_formats::rage::aitune::AiTunes>>,
    /// the body's collision hull as the fragment file has it
    pub hull: Option<mcla_formats::rage::bound::Hull>,
    /// the side windows' roll-down clips (`win_l_open`, `win_r_open` of the base fragment), left
    /// then right
    pub windows: [Option<WindowClip>; 2],
    /// the police light bar's spin (`cop_lights` of the base fragment; the cruiser only)
    pub cop_lights: Option<CopLights>,
    /// the auto spoiler's clip (`spoiler_raise` of the base fragment: the R8, the Gallardo, the Murcielagos)
    pub spoiler: Option<BoneClip>,
    /// the convertible roof's two clips (bound by F-53023 to the car-parts object's players +480 and +576): `clamshell`
    /// of the base fragment (the hatch over the folded roof, on the car's skeleton) and `skinned_top` of the skinned
    /// roof's own file (`conv_top<n>`, on that part's skeleton) - the eight convertibles whose roof moves
    pub clamshell: Option<BoneClip>,
    pub skinned_top: Option<BoneClip>,
    /// the dashboard needles' clips of the base fragment (D+68 `tach`, D+76 `speedo`, bound by F-53023 to the gauge
    /// records D+960 / D+992): one frame per 100 rpm / per mph (docs/reference/carparts/gauge_needles_rule.md)
    pub needles: [Option<BoneClip>; 2],
    /// the damage map's layout (`<car>_maxdamage`, the largest of the car's .r83 files, decoded RGBA8; the map's G
    /// and A after a reset - damagemap.rs)
    pub damage_layout: Option<(u32, u32, Vec<u8>)>,
}

/// A side window's clip as the base fragment holds it: `win_l_open` / `win_r_open`, a plain
/// crAnimation (21 frames, 0.667 s on the DB9) with a translation and a rotation track on one
/// bone - `win_l_anim` (tag 0x4137) / `win_r_anim` (0xd554), the bone the glass mesh is bound
/// to. The car's anim object binds it (F-26362 / F-53023) and the window controller
/// sets the player to clamp(time, 0, duration) (F-27851).
#[derive(Debug, Clone)]
pub struct WindowClip {
    pub tag: u16,
    pub duration: f32,
    pub anim: mcla_formats::rage::anim::Animation,
    /// the bone's parent in car space and the bone's own rest (bind) matrix in car space
    pub parent_world: Mat4,
    pub rest_world: Mat4,
    pub rest_local: Mat4,
}

impl WindowClip {
    pub fn load(res: &mcla_formats::rsc::Resource, sk: &Skeleton, name: &str) -> Option<WindowClip> {
        let anim = mcla_formats::rage::anim::animation_by_name(res, name)?;
        let tag = anim.tracks.first()?.bone_id;
        let bi = sk.bone_by_tag(tag)?;
        let b = &sk.bones[bi];
        let parent_world = sk.bones.get(b.parent).map_or(Mat4::IDENTITY, |p| p.world);
        Some(WindowClip { tag, duration: anim.duration, parent_world, rest_world: b.world, rest_local: b.local, anim })
    }

    /// The bone's local matrix at a clip time (clamped to the clip, never wrapped).
    pub fn local_at(&self, time: f32) -> Mat4 {
        use mcla_formats::rage::anim::{KIND_ROTATION, KIND_TRANSLATION};
        let last = (self.anim.frames.max(1) - 1) as f32;
        let f = if self.duration > 0.0 { (time / self.duration * last).clamp(0.0, last) } else { 0.0 };
        let (_, rest_r, rest_t) = self.rest_local.to_scale_rotation_translation();
        let t = self.anim.track(KIND_TRANSLATION, self.tag).map_or(rest_t, |tr| tr.data.vec(f));
        let r = self.anim.track(KIND_ROTATION, self.tag).map_or(rest_r, |tr| tr.data.rot(f));
        Mat4::from_rotation_translation(r, t)
    }

    /// What the bone's motion does to the glass, in car space: the meshes are baked at the
    /// rest pose, so this maps the rest pose to the pose at `time`.
    pub fn delta(&self, time: f32) -> Mat4 {
        self.parent_world * self.local_at(time) * self.rest_world.inverse()
    }
}

/// The police light bar's beacons (GitHub #17; docs/reference/hookmen/cop_lamps.md): the base fragment's `cop_lights`
/// clip (0.333 s, 11 frames) turns seven pivot bones a full turn about the vertical, each from its own start angle;
/// a `coplightred` / `coplightblue` bone hangs 0.05 m out from each. The car's animation object loops it all the time
/// (F-35036 stores the loop state every frame, F-27851 steps it: time += the frame's dt, back to 0 at the end), and
/// the glow pass faces each glow by its lamp's turning matrix - so each one sweeps past the camera three times a second.
#[derive(Debug, Clone)]
pub struct CopLights {
    pub duration: f32,
    pub anim: mcla_formats::rage::anim::Animation,
    /// per lamp: its pivot's tag, the pivot's parent in car space, the pivot's rest local matrix, the lamp bone's
    /// local matrix under the pivot and its rest place in car space
    pub lamps: Vec<(u16, Mat4, Mat4, Mat4, Vec3)>,
}

/// A clip of the base fragment that turns several bones of the car's skeleton (`spoiler_raise`: the R8's and the Gallardo's
/// spoiler bone, which the spoiler part hangs on by its matrix index; the Murcielago's wing and side intakes, base meshes):
/// the car's anim object plays it on the car's skeleton (F-53023 binds it to the controller D+864), so the bones it has
/// tracks for take the clip's locals and their children follow. Tracks of bones the car's skeleton lacks (the part
/// files' own) are not played.
#[derive(Debug, Clone)]
pub struct BoneClip {
    pub duration: f32,
    pub anim: mcla_formats::rage::anim::Animation,
    /// the bones that move: those with a track and their descendants, parents first
    pub bones: Vec<usize>,
    /// per bone of `bones`: its tag, whether it has a track, its parent, the parent's rest world (identity for a
    /// root), its rest local and its rest world in car space
    rest: Vec<(u16, bool, usize, Mat4, Mat4, Mat4)>,
}

impl BoneClip {
    pub fn load(res: &mcla_formats::rsc::Resource, sk: &Skeleton, name: &str) -> Option<BoneClip> {
        let anim = mcla_formats::rage::anim::animation_by_name(res, name)?;
        let tracked: Vec<usize> = anim.tracks.iter().filter_map(|t| sk.bone_by_tag(t.bone_id)).collect();
        if tracked.is_empty() {
            return None;
        }
        let moved = |mut i: usize| loop {
            if tracked.contains(&i) {
                return true;
            }
            match sk.bones.get(i) {
                Some(b) if b.parent < sk.bones.len() => i = b.parent,
                _ => return false,
            }
        };
        // (a skeleton lists a parent before its children)
        let bones: Vec<usize> = (0..sk.bones.len()).filter(|&i| moved(i)).collect();
        let rest = bones.iter().map(|&i| {
            let b = &sk.bones[i];
            (b.tag, tracked.contains(&i), b.parent, sk.bones.get(b.parent).map_or(Mat4::IDENTITY, |p| p.world), b.local, b.world)
        }).collect();
        Some(BoneClip { duration: anim.duration, anim, bones, rest })
    }

    /// The moved bones' deltas in car space at a clip time (clamped, never wrapped): pose world x rest world^-1, in
    /// the order of `bones` - what each bone's meshes and parts are moved by.
    pub fn deltas(&self, time: f32) -> Vec<Mat4> {
        use mcla_formats::rage::anim::{KIND_ROTATION, KIND_TRANSLATION};
        let last = (self.anim.frames.max(1) - 1) as f32;
        let f = if self.duration > 0.0 { (time / self.duration * last).clamp(0.0, last) } else { 0.0 };
        let mut world: Vec<Mat4> = Vec::with_capacity(self.bones.len());
        for (k, &(tag, tracked, parent, parent_rest, local, _)) in self.rest.iter().enumerate() {
            let local = if tracked {
                let (_, r, t) = local.to_scale_rotation_translation();
                let t = self.anim.track(KIND_TRANSLATION, tag).map_or(t, |tr| tr.data.vec(f));
                let r = self.anim.track(KIND_ROTATION, tag).map_or(r, |tr| tr.data.rot(f));
                Mat4::from_rotation_translation(r, t)
            } else {
                local
            };
            let pw = self.bones[..k].iter().position(|&b| b == parent).map_or(parent_rest, |j| world[j]);
            world.push(pw * local);
        }
        world.iter().zip(&self.rest).map(|(w, r)| *w * r.5.inverse()).collect()
    }
}

impl CopLights {
    pub fn load(res: &mcla_formats::rsc::Resource, sk: &Skeleton) -> Option<CopLights> {
        use mcla_formats::rage::anim::KIND_ROTATION;
        let anim = mcla_formats::rage::anim::animation_by_name(res, "cop_lights")?;
        let mut lamps = Vec::new();
        for tr in anim.tracks.iter().filter(|t| t.kind == KIND_ROTATION) {
            let Some(pi) = sk.bone_by_tag(tr.bone_id) else { continue };
            let pivot = &sk.bones[pi];
            let parent_world = sk.bones.get(pivot.parent).map_or(Mat4::IDENTITY, |p| p.world);
            for b in sk.bones.iter().filter(|b| b.parent == pi) {
                let n = b.name.to_ascii_lowercase();
                if n.starts_with("coplightred") || n.starts_with("coplightblue") {
                    lamps.push((tr.bone_id, parent_world, pivot.local, b.local, b.world.w_axis.truncate()));
                }
            }
        }
        (!lamps.is_empty()).then(|| CopLights { duration: anim.duration, anim, lamps })
    }

    /// Lamp `i`'s pivot in car space at clip time `time` (looped: back to 0 at the end, F-27851).
    fn pivot_at(&self, i: usize, time: f32) -> Mat4 {
        use mcla_formats::rage::anim::KIND_ROTATION;
        let (tag, parent, rest, _, _) = self.lamps[i];
        let last = (self.anim.frames.max(1) - 1) as f32;
        let t = if self.duration > 0.0 { time.rem_euclid(self.duration) } else { 0.0 };
        let (_, rest_r, rest_t) = rest.to_scale_rotation_translation();
        let r = self.anim.track(KIND_ROTATION, tag).map_or(rest_r, |tr| {
            if tr.chans.is_empty() || self.duration <= 0.0 || last <= 0.0 {
                // (a clip of several blocks, which the cop lights' is not: the keys of the loaded track)
                let f = if self.duration > 0.0 { (last / self.duration * t).clamp(0.0, last) } else { 0.0 };
                return tr.data.rot(f);
            }
            // (the clip player's sample F-50482, then the sampler F-47152 -> F-12216 as the drivers' clips run it)
            let (i, fr) = crate::drvanim::sample_pos(&self.anim, clip_time(self.anim.frames, self.duration, t));
            let mut d = crate::skin::FrameDof { flags: crate::skin::DOF_QUATERNION | crate::skin::DOF_NO_VALUE, v: [0.0; 4] };
            crate::drvanim::sample_track(tr, i, fr, &mut d);
            if d.flags & crate::skin::DOF_NO_VALUE == 0 { glam::Quat::from_array(d.v) } else { rest_r }
        });
        parent * Mat4::from_rotation_translation(r, rest_t)
    }

    /// Lamp `i`'s matrix in car space at clip time `time` (the glow's place and facing).
    pub fn lamp_at(&self, i: usize, time: f32) -> Mat4 {
        self.pivot_at(i, time) * self.lamps[i].3
    }

    /// What lamp `i`'s pivot does to its lens mesh at `time`, in car space: the lens meshes are rigid, each
    /// bound to its pivot bone and baked at the rest pose (docs/reference/hookmen/cop_lamps.md).
    pub fn lens_delta(&self, i: usize, time: f32) -> Mat4 {
        let (_, parent, rest, _, _) = self.lamps[i];
        self.pivot_at(i, time) * (parent * rest).inverse()
    }

    /// The lamp whose pivot has this bone tag.
    pub fn lamp_of_tag(&self, tag: u16) -> Option<usize> {
        self.lamps.iter().position(|l| l.0 == tag)
    }
}

/// The clip player's sample F-50482 with rounding off (as the car's animation object calls it): the frame
/// F = ((n - 1) / duration) x t, unrounded, and the time handed to the sampler F-47152, (duration x F) / (n - 1) - the round
/// trip moves t by an ulp in about a quarter of the cases (docs/reference/hookmen/clip_time_and_tactics.md A).
pub(crate) fn clip_time(frames: usize, duration: f32, t: f32) -> f32 {
    let n1 = (frames as i64 - 1) as f32;
    let f = (n1 / duration) * t;
    (duration * f) / n1
}

/// Slot classification used to pick the hinge bone for a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(Hash)]
pub enum Slot {
    Hood,
    Trunk,
    BumperF,
    BumperR,
    DoorL,
    DoorR,
    Steer,
    Spoiler,
    Exhaust,
    Intercooler,
    Skirts,
    Seats,
    /// body shell / fender kit (fenders0 stock, widebody0 for the wide kit)
    Body,
    Wheels,
    Paint,
    /// door interior panels: ride on the door bones but are never customised
    DoorLInt,
    DoorRInt,
    CarSpace,
    Unknown,
}

/// Customisable slots shown in the garage, in display order.
pub const CUSTOM_SLOTS: [Slot; 10] = [Slot::Paint, Slot::Wheels, Slot::Body, Slot::Hood, Slot::Spoiler, Slot::BumperF, Slot::BumperR, Slot::Skirts, Slot::Exhaust, Slot::Seats];

impl Slot {
    pub fn label(&self) -> &'static str {
        match self {
            Slot::Paint => "Paint",
            Slot::Wheels => "Rims",
            Slot::Hood => "Hood",
            Slot::Spoiler => "Spoiler",
            Slot::BumperF => "Front bumper",
            Slot::BumperR => "Rear bumper",
            Slot::Skirts => "Side skirts",
            Slot::Exhaust => "Exhaust",
            Slot::Seats => "Seats",
            Slot::Steer => "Steering wheel",
            Slot::Intercooler => "Intercooler",
            Slot::Trunk => "Trunk",
            Slot::DoorL => "Left door",
            Slot::DoorR => "Right door",
            Slot::Body => "Body kit",
            Slot::DoorLInt => "Door interior L",
            Slot::DoorRInt => "Door interior R",
            Slot::CarSpace => "Body",
            Slot::Unknown => "Other",
        }
    }
}

/// Selected variant index per customisable slot (0 = stock).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CarConfig {
    pub paint: usize,
    pub rim: usize,
    /// The folder name of the fitted rim (`resources/rims/<name>`), saved next to `rim` (MODS.md M-6 item 5): `rim` is a
    /// position in the game's rim folder list, which a rim mod changes; the name does not. Read first; a save without it
    /// keeps the position. Empty = the car's stock wheels. A rim whose mod is gone shows the stock wheels (`rim` 0) and
    /// keeps its name here until the player fits another, so it returns with the mod.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rim_name: String,
    /// NO PLATE, the port's addition to LICENSE PLATES (DECISIONS.md D28 "No plate"): Some(true) no plate is drawn on the
    /// car, Some(false) it is; None = the car's default, a mod car's `hide_plate` (else the plate is drawn).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_plate: Option<bool>,
    pub hood: usize,
    pub spoiler: usize,
    pub bumper_f: usize,
    pub bumper_r: usize,
    pub skirts: usize,
    pub exhaust: usize,
    pub seats: usize,
    #[serde(default)]
    pub body: usize,
    /// The parts the garage's other lists change, by the section of the car's part file
    /// (`headlight`, `taillight`, `steer_whl`, `post_gauge`, `blower`, `side_exhaust`): the
    /// part's index there, which is the number at the end of the model part's name
    /// (`headlight2`, `blower3`, `exh_side3` ...). Absent = 0, the stock part - or none,
    /// where the car has no part 0 of the kind (blowers, side exhausts).
    #[serde(default)]
    pub extra: std::collections::BTreeMap<String, usize>,
    /// Parts painted by themselves (the paint shop's PAINT OPTIONS: PARTS; the record's six
    /// paint entries): the part's kind ("hood" ...) -> its colour, as the screen shows it.
    #[serde(default)]
    pub part_paint: std::collections::BTreeMap<String, [u8; 3]>,
}

/// The model parts of `CarConfig::extra`: (section of the part file, the parts' name stem).
pub const EXTRA_PARTS: [(&str, &str); 9] = [("headlight", "headlight"), ("taillight", "taillight"), ("steer_whl", "steer_whl"), ("post_gauge", "post_gauge"), ("blower", "blower"), ("side_exhaust", "exh_side"),
    // (the bikes' three body parts: models bike_tail0..2, bike_tank0..2, bike_cowl0..2)
    ("bike_tail", "bike_tail"), ("bike_tank", "bike_tank"), ("bike_cowl", "bike_cowl")];

/// Keys of `CarConfig::extra` that are switches, not part numbers: "intercooler" (the
/// record's UseIntercooler: the intercooler is fitted - which model, `intercooler<n>`, goes
/// by the front bumper's number) and "carbon_hood" (CarbonFiberHood: the hood is drawn in
/// carbon fibre).
pub const EXTRA_FLAGS: [&str; 2] = ["intercooler", "carbon_hood"];

/// `CarConfig::extra` key: the convertible top is down (the options' CONVERTIBLE TOP; put
/// there by `Game::sync_extra_parts`, not a part of the vehicle).
pub const ROOF_DOWN: &str = "roof_down";

/// A part of the convertible roof: 0 the raised roof (`conv_topup<n>`), 1 the folded one
/// (`conv_topdown<n>`), 2 the skinned roof that is drawn while it moves (`conv_top<n>`).
pub fn roof_part(primary: &str) -> Option<u8> {
    let p = primary.to_ascii_lowercase();
    let digits = |r: &str| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit());
    if p.strip_prefix("conv_topup").map_or(false, digits) {
        Some(0)
    } else if p.strip_prefix("conv_topdown").map_or(false, digits) {
        Some(1)
    } else if p.strip_prefix("conv_top").map_or(false, digits) {
        Some(2)
    } else {
        None
    }
}

/// The skinned roof's (`conv_top<n>`) vertices of mesh `mi`: each one's four bones of the roof part's own skeleton and
/// weights - a skinned mesh's through its bone palette, as the characters' (skin.rs), the weights made to sum 1; a mesh
/// on one bone, that bone whole. None: the part has no skeleton.
pub fn roof_vertex_bones(part: &CarPart, mi: usize) -> Option<Vec<([u16; 4], [f32; 4])>> {
    let sk = part.skeleton.as_deref()?;
    let mesh = &part.meshes.get(mi)?.0;
    let nb = sk.bones.len() as u16;
    if mesh.blend_indices.is_empty() {
        let b = part.mesh_tag.get(mi).and_then(|&t| sk.bone_by_tag(t)).unwrap_or(0) as u16;
        return Some(vec![([b, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]); mesh.positions.len()]);
    }
    Some((0..mesh.positions.len()).map(|vi| {
        let mut w = mesh.blend_weights.get(vi).map(|w| w.to_array()).unwrap_or([1.0, 0.0, 0.0, 0.0]);
        let bi = mesh.blend_indices.get(vi).copied().unwrap_or([0; 4]);
        let mut b = [0u16; 4];
        for k in 0..4 {
            let s = mesh.bone_palette.get(bi[k] as usize).copied().unwrap_or(bi[k] as u16);
            if s >= nb {
                w[k] = 0.0;
            } else {
                b[k] = s;
            }
        }
        let sum: f32 = w.iter().sum();
        if sum > 1e-4 {
            w.iter_mut().for_each(|x| *x /= sum);
        } else {
            w = [1.0, 0.0, 0.0, 0.0];
        }
        (b, w)
    }).collect())
}

/// The skinned roof's bones moved in car space at the top's clip time `t`: per bone of its skeleton (`nb` of them) the
/// part's placement P x (pose world x rest world^-1, `BoneClip::deltas`) x P^-1; identity for a bone the clip leaves.
pub fn roof_bone_deltas(top: &BoneClip, place: Mat4, nb: usize, t: f32) -> Vec<Mat4> {
    let pi = place.inverse();
    let mut out = vec![Mat4::IDENTITY; nb.max(top.bones.iter().copied().max().map_or(0, |b| b + 1))];
    for (d, &b) in top.deltas(t).iter().zip(&top.bones) {
        out[b] = place * *d * pi;
    }
    out
}

/// A vertex of the skinned roof (car space at rest: `q`, normal `n`) posed by its bones' deltas, blended by its weights;
/// the normal turned likewise, its length (the port's binormal mark) kept. The roof's root is the identity on all
/// eight cars, so a skinned mesh's vertices at rest are its bind pose placed.
pub fn skin_vertex(by_bone: &[Mat4], q: Vec3, n: Vec3, b: [u16; 4], w: [f32; 4]) -> (Vec3, Vec3) {
    let (mut pq, mut pn) = (Vec3::ZERO, Vec3::ZERO);
    for k in 0..4 {
        if w[k] != 0.0 {
            let m = by_bone.get(b[k] as usize).copied().unwrap_or(Mat4::IDENTITY);
            pq += m.transform_point3(q) * w[k];
            pn += m.transform_vector3(n) * w[k];
        }
    }
    (pq, pn.normalize_or(Vec3::Y) * n.length())
}

/// If `primary` is a part of one of the `EXTRA_PARTS` kinds: its section and number.
pub fn extra_part(primary: &str) -> Option<(&'static str, usize)> {
    let p = primary.to_ascii_lowercase();
    EXTRA_PARTS.iter().find_map(|(sec, stem)| {
        let rest = p.strip_prefix(stem)?;
        (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())).then(|| (*sec, rest.parse().unwrap_or(0)))
    })
}

impl CarConfig {
    pub fn get(&self, slot: Slot) -> usize {
        match slot {
            Slot::Paint => self.paint,
            Slot::Wheels => self.rim,
            Slot::Hood => self.hood,
            Slot::Spoiler => self.spoiler,
            Slot::BumperF => self.bumper_f,
            Slot::BumperR => self.bumper_r,
            Slot::Skirts => self.skirts,
            Slot::Exhaust => self.exhaust,
            Slot::Seats => self.seats,
            Slot::Body => self.body,
            _ => 0,
        }
    }
    pub fn set(&mut self, slot: Slot, v: usize) {
        match slot {
            Slot::Paint => self.paint = v,
            Slot::Wheels => self.rim = v,
            Slot::Hood => self.hood = v,
            Slot::Spoiler => self.spoiler = v,
            Slot::BumperF => self.bumper_f = v,
            Slot::BumperR => self.bumper_r = v,
            Slot::Skirts => self.skirts = v,
            Slot::Exhaust => self.exhaust = v,
            Slot::Seats => self.seats = v,
            Slot::Body => self.body = v,
            _ => {}
        }
    }
}

/// MCLA_MOUNT_OLD / MCLA_WIDE_OLD, read once (D59: they were read for each part in `variants`, about a thousand reads
/// a car build).
fn mount_old() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MCLA_MOUNT_OLD").is_some())
}

fn wide_old() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MCLA_WIDE_OLD").is_some())
}

pub fn classify_slot(primary: &str, names: &[String]) -> Slot {
    let p = primary.to_ascii_lowercase();
    // the base body fragment is never a slot part, whatever its meshes are called
    let base = p.starts_with("body_0x");
    let any = |pat: &str| !base && names.iter().any(|n| n.to_ascii_lowercase().contains(pat));
    if p.starts_with("hood") || p.starts_with("hd") || any("hood") && !p.contains("scoop") {
        Slot::Hood
    } else if p.starts_with("trunk") || p.starts_with("hatch") || p.starts_with("tailgate") {
        Slot::Trunk
    } else if p.starts_with("bumper_f") || p.starts_with("bumf") {
        Slot::BumperF
    } else if p.starts_with("bumper_r") || p.starts_with("bumr") {
        Slot::BumperR
    } else if (p.starts_with("door_l") && p.contains("int")) || p.starts_with("interior_door_l") {
        Slot::DoorLInt
    } else if (p.starts_with("door_r") && p.contains("int")) || p.starts_with("interior_door_r") {
        Slot::DoorRInt
    } else if p.starts_with("door_l") && !p.contains("int") {
        Slot::DoorL
    } else if p.starts_with("door_r") && !p.contains("int") {
        Slot::DoorR
    } else if p.starts_with("steer") {
        Slot::Steer
    } else if p.starts_with("spoiler") || p.starts_with("splr") || p.starts_with("wing") {
        Slot::Spoiler
    } else if p.starts_with("exh") || p.starts_with("exst") {
        Slot::Exhaust
    } else if p.starts_with("fenders") || p.starts_with("pfenders") || p.starts_with("widebody") {
        Slot::Body
    } else if p.starts_with("intercooler") || p.starts_with("ic0") {
        Slot::Intercooler
    } else if p.starts_with("skirts") || p.starts_with("ss0") {
        Slot::Skirts
    } else if p.starts_with("seats_f") {
        Slot::Seats
    } else if p.starts_with("interior") || p.starts_with("headlight") || p.starts_with("taillight") || p.starts_with("seats") || p.starts_with("roof") || p.starts_with("mirror") || p.starts_with("grill") || p.starts_with("body") || p.starts_with("chassis") {
        Slot::CarSpace
    } else {
        Slot::Unknown
    }
}

/// Global bone ids used by the vehicle skeletons for the customisation slots
/// (identical across every car; derived statistically from the whole car set).
/// the bone the add-on gauge stands on
pub const POST_GAUGE_TAG: u16 = 12783;
/// the stock spoiler that moves by itself (`spoiler_raise`; the Audi R8's) has its own bone
pub const ACTIVE_SPOILER_TAG: u16 = 60148;
/// the spoiler bone of the cars whose lid is no trunk (engine cover, hatch glass)
pub const SPOILER_TAG: u16 = 16868;

/// The bones a spoiler may stand on, first one the car has: the stock spoiler of the R8 on the
/// active spoiler's bone (reference: the original's draws of `spoiler0` have their origin at
/// that bone + the part's own bone, capture tg_12), any spoiler on the car's spoiler bone
/// (R8, Murcielago, Ford GT, Cobra), else on the trunk lid.
pub fn spoiler_tags(primary: &str) -> Vec<u16> {
    if mount_old() {
        return vec![33531];
    }
    let p = primary.to_ascii_lowercase();
    if p == "spoiler0" {
        vec![ACTIVE_SPOILER_TAG, SPOILER_TAG, 33531]
    } else {
        vec![SPOILER_TAG, 33531]
    }
}

pub fn slot_tag(slot: Slot) -> Option<u16> {
    Some(match slot {
        Slot::Hood => 33332,
        Slot::BumperF | Slot::Intercooler => 13687,
        Slot::BumperR | Slot::Exhaust => 13699,
        Slot::DoorL | Slot::DoorLInt => 27940,
        Slot::DoorR | Slot::DoorRInt => 25582,
        Slot::Steer => 18166,
        Slot::Spoiler | Slot::Trunk => 33531,
        _ => return None,
    })
}

/// Structural fallback: door bones are the parents of the mirror (0x4137 / 0xd554) and
/// door-handle (0x6da3 / 0xea01) bones, which keep their ids even when the door tag differs.
pub fn infer_slot_bone(slot: Slot, sk: &Skeleton) -> Option<usize> {
    let left = match slot {
        Slot::DoorL | Slot::DoorLInt => true,
        Slot::DoorR | Slot::DoorRInt => false,
        _ => return None,
    };
    // 0. the door hinge chain: root (tag 0x20f1/0x98d6 left, 0x20f7/0x0927 right) -> pivot -> door bone
    let root_tags: &[u16] = if left { &[0x20f1, 0x98d6] } else { &[0x20f7, 0x0927] };
    for tag in root_tags {
        if let Some(root) = sk.bone_by_tag(*tag) {
            let pivots: Vec<usize> = (0..sk.bones.len()).filter(|&i| sk.bones[i].parent == root).collect();
            for pv in pivots {
                let doors: Vec<usize> = (0..sk.bones.len()).filter(|&i| sk.bones[i].parent == pv).collect();
                // the door bone is the one that itself has children (handle / mirror); else the first
                if let Some(d) = doors.iter().copied().find(|&d| sk.bones.iter().any(|b| b.parent == d)).or(doors.first().copied()) {
                    return Some(d);
                }
            }
        }
    }
    // 1. the mirror / handle child ids used by most cars
    let child_tags: &[u16] = if left { &[0x4137, 0x6da3] } else { &[0xd554, 0xea01] };
    for tag in child_tags {
        if let Some(ci) = sk.bone_by_tag(*tag) {
            let p = sk.bones[ci].parent;
            if p < sk.bones.len() {
                return Some(p);
            }
        }
    }
    // 2. structural: every door bone owns a door-handle child whose rest rotation is the
    //    same fixed tilt (y axis = (0, 0.4, -0.92)); the handle's parent is the door bone
    let mut best: Option<(usize, f32)> = None;
    for (i, b) in sk.bones.iter().enumerate() {
        let y = b.world.y_axis.truncate();
        if (y.y - 0.4).abs() < 0.06 && (y.z + 0.92).abs() < 0.06 && y.x.abs() < 0.06 {
            let p = b.parent;
            if p < sk.bones.len() {
                let t = sk.bones[p].world.w_axis.truncate();
                if t.x.abs() > 0.5 && (t.x < 0.0) == left && t.y > 0.4 && t.y < 1.2 {
                    // prefer the hinge closest to the front door region
                    let score = (t.z + 0.8).abs();
                    if best.map_or(true, |(_, s)| score < s) {
                        best = Some((p, score));
                    }
                }
            }
        }
    }
    best.map(|b| b.0)
}

/// Candidate hinge bone translations for a slot (world bone positions matching the slot's region).
pub fn slot_candidates(slot: Slot, sk: &Skeleton) -> Vec<Vec3> {
    let ts: Vec<Vec3> = (0..sk.bones.len()).map(|i| sk.translation(i)).collect();
    let f: Box<dyn Fn(Vec3) -> bool> = match slot {
        Slot::Hood => Box::new(|t: Vec3| t.x.abs() < 0.08 && t.y > 0.6 && t.z < -0.3),
        Slot::Trunk | Slot::Spoiler => Box::new(|t: Vec3| t.x.abs() < 0.08 && t.y > 0.6 && t.z > 0.3),
        Slot::BumperF | Slot::Intercooler => Box::new(|t: Vec3| t.x.abs() < 0.08 && t.y < 0.7 && t.z < -1.0),
        Slot::BumperR | Slot::Exhaust => Box::new(|t: Vec3| t.x.abs() < 0.08 && t.y < 0.7 && t.z > 1.0),
        Slot::DoorL => Box::new(|t: Vec3| t.x < -0.5 && t.y > 0.45 && t.y < 1.05 && t.z.abs() < 1.0),
        Slot::DoorR => Box::new(|t: Vec3| t.x > 0.5 && t.y > 0.45 && t.y < 1.05 && t.z.abs() < 1.0),
        Slot::Steer => Box::new(|t: Vec3| t.x < -0.15 && t.x > -0.5 && t.y > 0.75 && t.y < 1.05 && t.z < -0.3 && t.z > -0.9),
        _ => Box::new(|_t: Vec3| false),
    };
    let mut v: Vec<Vec3> = ts.into_iter().filter(|t| f(*t)).collect();
    v.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap().then(a.y.partial_cmp(&b.y).unwrap()).then(a.z.partial_cmp(&b.z).unwrap()));
    v.dedup_by(|a, b| a.distance(*b) < 0.01);
    v
}

/// Pick the candidate whose placed bounding box fits the body volume best.
pub fn best_anchor(slot: Slot, cands: &[Vec3], pmin: Vec3, pmax: Vec3, body_min: Vec3, body_max: Vec3, sill: f32) -> Option<Vec3> {
    let mut best: Option<(f32, Vec3)> = None;
    for &a in cands {
        let mn = pmin + a;
        let mx = pmax + a;
        let out = (body_min - mn).max(Vec3::ZERO) + (mx - body_max).max(Vec3::ZERO);
        let mut score = out.x + out.y * 2.0 + out.z;
        // doors: bottom should sit at the sill
        if matches!(slot, Slot::DoorL | Slot::DoorR) {
            score += (mn.y - sill).abs() * 2.0;
        }
        if best.map_or(true, |b| score < b.0) {
            best = Some((score, a));
        }
    }
    best.map(|b| b.1)
}

/// The order in which the outlet bones are looked for (F-59267): the base body's skeleton first, then
/// the drawn parts in the order of their slots (the part-name table 0x827E9608).
pub(crate) fn outlet_rank(p: &CarPart) -> usize {
    if p.is_base {
        return 0;
    }
    let n = p.primary.to_ascii_lowercase();
    1 + crate::mc4::PARTS.iter().position(|s| n.strip_prefix(s).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))).unwrap_or(99)
}

/// The three LOD levels of the body fragment that carries the car skeleton (same hashes on every car).
const BASE_FRAGMENTS: &[&str] = &["0x0de3ddb3.r63", "0x7b0cd281.r63", "0xf9785b04.r63"];

const BASE_PARTS: &[&str] = &[
    "interior0", "door_l_int0", "door_r_int0", "interior_door_l", "interior_door_r", "arm_front_l", "arm_front_r", "arm_rear_l", "arm_rear_r",
    "guide_rear_l", "guide_rear_r", "fenders0", "taillight0", "headlight0", "exh_pipe0", "seats_f0", "seats_p0",
    "steer_00", "hood0", "door_l0", "door_r0", "bumper_f0", "bumper_r0", "skirts0", "trunk0", "roof0", "mirror_l0",
    "mirror_r0", "wing0", "grill0", "body0", "chassis0", "dash0", "engine0", "frame0", "underbody0",
];

fn part_names(res: &mcla_formats::rsc::Resource) -> Vec<String> {
    let v = &res.data[..res.virtual_size];
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if v[i].is_ascii_lowercase() {
            let start = i;
            while i < v.len() && (v[i].is_ascii_alphanumeric() || v[i] == b'_') {
                i += 1;
            }
            if i < v.len() && v[i] == 0 && i - start >= 4 && i - start <= 48 {
                let s = String::from_utf8_lossy(&v[start..i]).to_string();
                if !s.ends_with(".dds") && !s.contains("sampler") && !out.contains(&s) {
                    out.push(s);
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Every NUL-terminated identifier (any case) in a part catalog resource.
fn catalog_names(res: &mcla_formats::rsc::Resource) -> Vec<String> {
    let v = &res.data[..];
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        if v[i].is_ascii_alphabetic() {
            let start = i;
            while i < v.len() && (v[i].is_ascii_alphanumeric() || v[i] == b'_') {
                i += 1;
            }
            if i < v.len() && v[i] == 0 && i - start >= 4 && i - start <= 48 {
                out.push(String::from_utf8_lossy(&v[start..i]).to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// `root`: the name of the part's own root bone, which is the part's name (`exh_side2`,
/// `spoiler3`, `subbumf0`). It is taken where the scan of the file finds no part name: the scan
/// reads stray bytes into names (`aspoiler3`, `psubbumf0`) or meets a bone first (`nitro0` in
/// the side exhausts), and such parts were never drawn.
fn primary_name(names: &[String], root: &str) -> String {
    // (a roof part is named by its root bone: the Solstice's skinned roof lists `roof_spine_null`, a bone, among its
    // names, which the slot rule below would take)
    if roof_part(root).is_some() {
        return root.to_string();
    }
    let slot_re = |s: &str| {
        let ok = s.starts_with("hood")
            || s.starts_with("door_")
            || s.starts_with("bumper_")
            || s.starts_with("fenders")
            || s.starts_with("widebody")
            || s.starts_with("pfenders")
            || s.starts_with("skirts")
            || s.starts_with("spoiler")
            || s.starts_with("headlight")
            || s.starts_with("taillight")
            || s.starts_with("interior")
            || s.starts_with("seats_")
            || s.starts_with("steer_")
            || s.starts_with("exh_pipe")
            || s.starts_with("arm_")
            || s.starts_with("guide_")
            || s.starts_with("intercooler")
            || s.starts_with("post_gauge")
            || s.starts_with("occluder")
            || s.starts_with("trunk")
            || s.starts_with("roof")
            || s.starts_with("mirror")
            || s.starts_with("wing")
            || s.starts_with("grill")
            || s.starts_with("body")
            || s.starts_with("chassis")
            || s.starts_with("hood_wide")
            || s.starts_with("neon")
            || s.starts_with("scoop")
            || s.starts_with("nitrous")
            || s.starts_with("hydraulics");
        ok && !s.contains("anim") && !s.starts_with("glow")
    };
    let root_ok = !root.is_empty() && root.len() >= 4 && root.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && !mount_old();
    names.iter().find(|s| slot_re(s)).cloned().unwrap_or_else(|| if root_ok { root.to_string() } else { names.first().cloned().unwrap_or_default() })
}

/// The body draw's two slot tables (F-92759, the same gate in F-14987 and F-19470), one byte a slot of the part
/// name table (`mc4::PARTS`, 55 slots): a slot's part is drawn when the table the record's wide body kit picks has a 1
/// there - the two tables the gate at A-85545 reads, the wide one 64 bytes after the other. Slots 23 / 24 (the exhaust
/// tips, side exhaust) and 54
/// (the occluder) are drawn elsewhere.
pub const SLOT_TABLE_NORMAL: [u8; 55] = [
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
];
pub const SLOT_TABLE_WIDE: [u8; 55] = [
    1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
];

/// The original's slot of a part, by the loader's `<slot name><index>` (F-29562 names every fragment so from the name
/// table): the longest slot name the part's name starts with, a digit after it. The port's part names follow the
/// fragments' own; two kits name their wide doors `door_l_widebody` / `door_r_widebody` (slots 41 / 42).
pub fn original_slot(primary: &str) -> Option<usize> {
    match primary {
        "door_l_widebody" => return Some(41),
        "door_r_widebody" => return Some(42),
        _ => {}
    }
    let mut best: Option<(usize, usize)> = None;
    for (i, s) in crate::mc4::PARTS.iter().take(55).enumerate() {
        if let Some(rest) = primary.strip_prefix(s) {
            if rest.bytes().next().is_some_and(|b| b.is_ascii_digit()) && best.map_or(true, |(_, l)| s.len() > l) {
                best = Some((i, s.len()));
            }
        }
    }
    best.map(|(i, _)| i)
}

/// Whether the body draw shows a part with the wide body kit fitted (`wide`) or not: its slot's byte in the table
/// the kit picks. Parts outside the 55 slots, the exhaust slots and the base body are always drawn here.
pub fn kit_allows(primary: &str, wide: bool) -> bool {
    match original_slot(primary) {
        Some(s) if !matches!(s, 23 | 24 | 54) => (if wide { SLOT_TABLE_WIDE } else { SLOT_TABLE_NORMAL })[s] != 0,
        _ => true,
    }
}

/// Whether a parsed vehicle `.r50` is the disc's unfilled template (missing `vehSim`/`vehGyro`,
/// zero body size or inertia, or all forward gears equal to `4.0`) rather than a finished tune.
pub fn is_template_tune(res: &mcla_formats::rsc::Resource) -> bool {
    let Some(sim) = mcla_formats::rage::simtune::SimTunes::parse(res) else {
        return true;
    };
    let s = &sim.base.s;
    if s.size_x <= 0.0 || s.size_y <= 0.0 || s.size_z <= 0.0 || s.inertia_x <= 0.0 || s.inertia_y <= 0.0 || s.inertia_z <= 0.0 {
        return true;
    }
    if let Some(vt) = mcla_formats::rage::vehtune::VehTune::parse(res) {
        if vt.engine.gears.len() >= 2 && vt.engine.gears.iter().all(|&g| (g - 4.0).abs() < 1e-4) {
            return true;
        }
    }
    false
}

fn r50_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("r50")))
        .collect();
    v.sort();
    v
}

/// Select the `.r50` tuning file(s) for `name`:
/// - Cut GT-R (`catalog::CUT_GTR`): prefer the first non-template `.r50` in `mod_r50` (loaded mod
///   overlays), then in `own` (`car_dir`); fall back to the donor (`vp_aud_r8_08`) only when absent,
///   unreadable, or still the disc's unfilled template.
/// - Mod cars with `donors.tune`: the donor's tuning wins unconditionally (`manifest.md` row 4).
/// - All other cars: `own`.
fn resolve_tune_r50_with_overlay(car_dir: &Path, name: &str, own: Vec<PathBuf>, mod_r50: &[PathBuf], log_choice: bool) -> Vec<PathBuf> {
    let Some(donor) = crate::catalog::tune_donor(name) else {
        return own;
    };
    if name.eq_ignore_ascii_case(crate::catalog::CUT_GTR) {
        for (source, path) in mod_r50.iter().map(|p| ("mod", p)).chain(own.iter().map(|p| ("data", p))) {
            if let Ok(res) = load_resource_file(path) {
                if !is_template_tune(&res) {
                    if log_choice {
                        log::info!("car {}: using own tuning from {} ({})", name, source, path.display());
                    }
                    return vec![path.clone()];
                }
            }
        }
        let reason = if mod_r50.is_empty() && own.is_empty() { "no .r50 found" } else { "unfilled template .r50" };
        let theirs = r50_files(&car_dir.with_file_name(donor));
        if !theirs.is_empty() {
            if log_choice {
                log::info!("car {}: tuning of {} ({})", name, donor, reason);
            }
            return theirs;
        }
        return own;
    }
    let donor_dir = if crate::modcars::is_mod_car(name) { crate::modcars::disc_vehicle_dir(donor).unwrap_or_default() } else { car_dir.with_file_name(donor) };
    let theirs = r50_files(&donor_dir);
    if !theirs.is_empty() {
        if log_choice {
            log::info!("car {}: tuning of {}", name, donor);
        }
        return theirs;
    }
    own
}

fn resolve_tune_r50(car_dir: &Path, name: &str, own: Vec<PathBuf>, log_choice: bool) -> Vec<PathBuf> {
    let mut mod_r50 = Vec::new();
    if name.eq_ignore_ascii_case(crate::catalog::CUT_GTR) {
        if let Some(set) = crate::modfs::set() {
            for f in set.list_dir(&format!("resources/vehicle/{}", name.to_ascii_lowercase())) {
                if f.rel().to_ascii_lowercase().ends_with(".r50") {
                    if let Some(p) = f.disk_path().filter(|p| p.is_file()) {
                        mod_r50.push(p);
                    }
                }
            }
            mod_r50.sort();
        }
    }
    resolve_tune_r50_with_overlay(car_dir, name, own, &mod_r50, log_choice)
}

/// A car's AI tuning (the .r50 files of its folder, or of its tuning donor's) without building the car: the racer of a
/// cruising man exists before his car does (docs/reference/ai/cruise_streamed_out.md, phase B).
pub fn load_aitunes(car_dir: &Path) -> Option<std::sync::Arc<mcla_formats::rage::aitune::AiTunes>> {
    let name = car_dir.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let r50 = resolve_tune_r50(car_dir, &name, r50_files(car_dir), false);
    r50.iter().find_map(|p| load_resource_file(p).ok().and_then(|res| mcla_formats::rage::aitune::AiTunes::parse(&res))).map(std::sync::Arc::new)
}

pub fn load_car(assets: &Assets, car_dir: &Path) -> Result<CarAsset> {
    let name = car_dir.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut r83 = Vec::new();
    let mut r63 = Vec::new();
    let mut r50 = Vec::new();
    let mut r19 = Vec::new();
    for e in std::fs::read_dir(car_dir).with_context(|| format!("list {}", car_dir.display()))? {
        let p = e?.path();
        match p.extension().and_then(|x| x.to_str()) {
            Some("r83") => r83.push(p),
            Some("r63") => r63.push(p),
            Some("r50") => r50.push(p),
            Some("r19") => r19.push(p),
            _ => {}
        }
    }
    r50.sort();
    // (a car that drives on another's tuning file: catalog::tune_donor; the cut GT-R uses its own
    // non-template `.r50` when present in a mod overlay or data folder before falling back to the R8)
    r50 = resolve_tune_r50(car_dir, &name, r50, true);
    // "_dub" editions only ship the parts that differ; everything else comes from the parent car
    let mut parent_files: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut parent_r83: Vec<PathBuf> = Vec::new();
    if let Some(parent_name) = name.strip_suffix("_dub") {
        let parent = car_dir.with_file_name(parent_name);
        if parent.is_dir() {
            let have: std::collections::HashSet<std::ffi::OsString> = r63.iter().filter_map(|p| p.file_name().map(|n| n.to_os_string())).collect();
            if let Ok(rd) = std::fs::read_dir(&parent) {
                for e in rd.flatten() {
                    let p = e.path();
                    match p.extension().and_then(|x| x.to_str()) {
                        Some("r63") if !p.file_name().map_or(false, |n| have.contains(n)) => {
                            parent_files.insert(p.clone());
                            r63.push(p);
                        }
                        Some("r83") => parent_r83.push(p),
                        _ => {}
                    }
                }
            }
            log::info!("car {}: merged {} part files from parent {}", name, parent_files.len(), parent_name);
        }
    }
    let tune = r50.iter().find_map(|p| load_resource_file(p).ok().and_then(|res| mcla_formats::rage::vehtune::VehTune::parse(&res)));
    let mut simtune = r50.iter().find_map(|p| load_resource_file(p).ok().and_then(|res| mcla_formats::rage::simtune::SimTunes::parse(&res)));
    if name.eq_ignore_ascii_case(crate::catalog::CUT_GTR) {
        if let Some(s) = simtune.as_ref() {
            if s.fender_edge[0][0] <= 0.0 && s.fender_edge[1][0] <= 0.0 {
                log::warn!("car {}: custom .r50 has zero FenderEdge; wheel half-track will fall back to model positions", name);
            }
        }
    }
    let vehmods = r50.iter().find_map(|p| load_resource_file(p).ok().and_then(|res| crate::tunebuild::VehMods::parse(&res))).map(std::sync::Arc::new);
    // (the car's stock set-up decides its wheels, as it does in the original for every car)
    let fit = simtune.as_mut().and_then(|s| {
        let cfg = crate::modcars::setup_file(&name).or_else(|| car_dir.parent().map(|v| v.join("configs").join(format!("{name}.xcc")))).and_then(|p| std::fs::read(p).ok())?;
        s.fit(&cfg)
    });
    if let Some(f) = fit.as_ref() {
        log::info!("car {}: wheels as set up: {:?}", name, f);
    }
    // (a live rear axle: the part whose skeleton has the bone `axle0` - F-13644 looks it up
    // by that name and hands its matrix to the rear vehAxle)
    if let Some(s) = simtune.as_mut() {
        let bone = r63.iter().filter(|p| p.file_name().map_or(false, |n| n.to_string_lossy().eq_ignore_ascii_case("0x038c6bf5.r63"))).find_map(|p| {
            let sk = Skeleton::parse(&load_resource_file(p).ok()?).ok().flatten()?;
            let b = sk.bones.iter().find(|b| b.name.eq_ignore_ascii_case("axle0")).or(sk.bones.first().filter(|_| sk.bones.len() == 1))?;
            Some([b.local.x_axis.truncate().to_array(), b.local.y_axis.truncate().to_array(), b.local.z_axis.truncate().to_array(), b.local.w_axis.truncate().to_array()])
        });
        if let Some(m) = bone {
            log::info!("car {}: live rear axle, its bone at z {:.4}", name, m[3][2]);
        }
        s.base.axle_bone_z = bone.map(|m| m[3][2]);
        s.mods.axle_bone_z = bone.map(|m| m[3][2]);
        s.base.axle_bone = bone;
        s.mods.axle_bone = bone;
        // (Z3: a steered wheel turns about its part's own up, wheel +400 - straight up on a car; a
        // motorcycle's front wheel hangs in a raked fork: the first skeleton with a bone whose
        // second row leans along the car gives the axis)
        let axis = r63.iter().find_map(|p| {
            let sk = Skeleton::parse(&load_resource_file(p).ok()?).ok().flatten()?;
            // (a hub on the centre line: only a motorcycle has one)
            let b = sk.bones.iter().find(|b| b.name.to_ascii_lowercase().starts_with("hub") && b.local.w_axis.x.abs() < 0.06 && b.local.y_axis.x == 0.0 && b.local.y_axis.z.abs() > 0.05 && b.local.y_axis.y > 0.5 && b.local.x_axis.x.abs() > 0.99)?;
            Some((b.name.clone(), b.local.y_axis.truncate().to_array()))
        });
        if let Some((bone, a)) = axis.as_ref() {
            log::info!("car {}: steering axis {:?} from bone {} ", name, a, bone);
        }
        s.base.steer_axis = axis.as_ref().map(|a| a.1);
        s.mods.steer_axis = axis.as_ref().map(|a| a.1);
    }
    let simtune = simtune.map(std::sync::Arc::new);
    let aitune = r50.iter().find_map(|p| load_resource_file(p).ok().and_then(|res| mcla_formats::rage::aitune::AiTunes::parse(&res))).map(std::sync::Arc::new);
    if let Some(s) = simtune.as_ref() {
        let b = &s.base;
        log::info!(
            "car {}: sim tune mass {:.0} gravity {:.2} fric {:.2}/{:.2} slide {:.2}/{:.2} opt slip {:.2}/{:.2} hp {:.0} gears {} drivetrain {}",
            name, b.s.mass, b.s.bound_gravity, b.wheel_front.static_fric, b.wheel_back.static_fric, b.wheel_front.sliding_fric, b.wheel_back.sliding_fric, b.wheel_front.optimum_slip, b.wheel_back.optimum_slip, b.engine.s.max_hp, b.trans.gears, b.drivetrain_type
        );
    }
    if let Some(t) = tune.as_ref() {
        log::info!("car {}: tuning mass {} dims {:?} drivetrain {} top {:.1} m/s gears {:?} redline {:.0} hp {:.0} grip {:.2}/{:.2} steer {:.2} accel samples {}", name, t.mass, t.dims, t.drivetrain, t.engine.top_speed, t.engine.gears, t.redline, t.horsepower, t.front.grip, t.rear.grip, t.front.steer, t.engine.accel.len());
    } else {
        log::warn!("car {}: no tuning resource", name);
    }
    // (the collision hull: any of the car's own fragment files carries it; a "_dub" edition's
    // may be its parent's)
    let hull = r83.iter().chain(parent_r83.iter()).find_map(|p| load_resource_file(p).ok().and_then(|res| mcla_formats::rage::bound::find_hull(&res)));
    // (a car's two texture dictionaries `<car>.xtp` and `<car>.xtl` hold the same textures, the
    // .xtl's at half size: the player car's getter F-70899 takes the .xtp when it is loaded, and the
    // traffic type loader F-39685 asks for the .xtp only - so it goes first, and a traffic car
    // never reads the .xtl)
    let tp = format!("{:#010x}.r83", mcla_formats::hash::joaat(&format!("{name}.xtp")));
    let tl = format!("{:#010x}.r83", mcla_formats::hash::joaat(&format!("{name}.xtl")));
    let file_is = |p: &PathBuf, f: &str| p.file_name().map_or(false, |n| n.to_string_lossy().eq_ignore_ascii_case(f));
    if name.starts_with("va_") && r83.iter().any(|p| file_is(p, &tp)) {
        r83.retain(|p| !file_is(p, &tl));
    }
    r83.sort_by_key(|p| !file_is(p, &tp));
    if let Some(parent_name) = name.strip_suffix("_dub") {
        let ptp = format!("{:#010x}.r83", mcla_formats::hash::joaat(&format!("{parent_name}.xtp")));
        parent_r83.sort_by_key(|p| !file_is(p, &ptp));
    }
    // main: the r83 whose shader group has the most named shaders
    let mut shaders = Vec::new();
    let mut textures: HashMap<u32, Texture> = HashMap::new();
    let mut damage_layout: Option<(u32, u32, Vec<u8>)> = None;
    for p in &r83 {
        let res = load_resource_file(p)?;
        let d = Drawable::parse(&res)?;
        if d.shader_group.shaders.len() > shaders.len() {
            shaders = d.shader_group.shaders;
        }
        let rd = Rd::new(&res);
        for t in Texture::find_by_suffix(&rd, "_maxdamage") {
            if damage_layout.as_ref().map_or(true, |l| t.width > l.0) {
                damage_layout = Some((t.width, t.height, t.to_rgba8_gpu()));
            }
        }
        for (h, o) in &d.texture_offsets {
            if let Ok(t) = Texture::parse(&rd, *o) {
                textures.entry(*h).or_insert(t);
            }
        }
    }
    // parent shader group (+ its textures) for the merged parts
    let mut shaders_parent: Vec<Shader> = Vec::new();
    for p in &parent_r83 {
        if let Ok(res) = load_resource_file(p) {
            if let Ok(d) = Drawable::parse(&res) {
                if d.shader_group.shaders.len() > shaders_parent.len() {
                    shaders_parent = d.shader_group.shaders;
                }
                let rd = Rd::new(&res);
                for (h, o) in &d.texture_offsets {
                    if let Ok(t) = Texture::parse(&rd, *o) {
                        textures.entry(*h).or_insert(t);
                    }
                }
            }
        }
    }
    let parts: Vec<CarPart> = r63
        .par_iter()
        .filter_map(|p| {
            let res = load_resource_file(p).ok()?;
            let names = part_names(&res);
            let d = Drawable::parse(&res).ok()?;
            let frag_sk = Skeleton::parse(&res).ok().flatten();
            let nbones = frag_sk.as_ref().map(|s| s.bones.len()).unwrap_or(0);
            let mut meshes = Vec::new();
            let mut mesh_bone = Vec::new();
            let mut mesh_tag = Vec::new();
            let mut mesh_wheel = Vec::new();
            let mut mn = Vec3::splat(f32::INFINITY);
            let mut mx = Vec3::splat(f32::NEG_INFINITY);
            let mut tris = 0;
            for m in d.models {
                let bm = frag_sk.as_ref().and_then(|s| s.bones.get(m.bone as usize)).map(|b| b.world).unwrap_or(Mat4::IDENTITY);
                let btag = frag_sk.as_ref().and_then(|s| s.bones.get(m.bone as usize)).map_or(0, |b| b.tag);
                let wheel = frag_sk.as_ref().and_then(|s| s.bones.get(m.bone as usize)).and_then(|b| b.name.to_ascii_lowercase().strip_prefix("wheel_").and_then(|k| k.parse::<usize>().ok())).filter(|&i| i < 6);
                for (mesh, si) in m.parts {
                    let (a, b) = mesh.bbox();
                    let (a, b) = if bm == Mat4::IDENTITY {
                        (a, b)
                    } else {
                        let mut lo = Vec3::splat(f32::INFINITY);
                        let mut hi = Vec3::splat(f32::NEG_INFINITY);
                        for i in 0..8 {
                            let c = Vec3::new(if i & 1 == 0 { a.x } else { b.x }, if i & 2 == 0 { a.y } else { b.y }, if i & 4 == 0 { a.z } else { b.z });
                            let w = bm.transform_point3(c);
                            lo = lo.min(w);
                            hi = hi.max(w);
                        }
                        (lo, hi)
                    };
                    mn = mn.min(a);
                    mx = mx.max(b);
                    tris += mesh.indices.len() / 3;
                    meshes.push((mesh, si));
                    mesh_bone.push(bm);
                    mesh_tag.push(btag);
                    mesh_wheel.push(wheel);
                }
            }
            if meshes.is_empty() {
                return None;
            }
            let primary = primary_name(&names, frag_sk.as_ref().and_then(|s| s.bones.first()).map_or("", |b| b.name.as_str()));
            let is_anim = names.iter().any(|n| n.contains("_anim") || n.ends_with("_open") || n.ends_with("_close"));
            let fname = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let is_base = BASE_FRAGMENTS.contains(&fname.as_str());
            let stock = (!is_anim || is_base) && (is_base || names.iter().any(|n| n.ends_with("_stk") || n.to_ascii_lowercase().ends_with("_dub")) || BASE_PARTS.contains(&primary.as_str()));
            let sockets: Vec<(String, Mat4)> = frag_sk.as_ref().map(|s| s.bones.iter().filter(|b| { let n = b.name.to_ascii_lowercase(); n.starts_with("exh_primary") || n.starts_with("exh_secondary") }).map(|b| (b.name.to_ascii_lowercase(), b.world)).collect()).unwrap_or_default();
            Some(CarPart { file: p.clone(), names, primary: if is_base { format!("body_{}", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()) } else { primary }, stock, meshes, mesh_bone, mesh_tag, mesh_wheel, tris, min: mn, max: mx, transform: Mat4::IDENTITY, placed: true, is_base, bones: nbones, from_parent: parent_files.contains(p), sockets, skeleton: frag_sk.map(std::sync::Arc::new), matrix_index: Rd::new(&res).u32(52) })
        })
        .collect();
    // skeleton: the LOD0 base fragment; otherwise the part file with the most bone matrices
    let mut skeleton: Option<Skeleton> = None;
    if let Some(p) = r63.iter().find(|p| p.file_name().map_or(false, |n| n.to_string_lossy().eq_ignore_ascii_case("0xf9785b04.r63"))) {
        if let Ok(res) = load_resource_file(p) {
            if let Ok(Some(sk)) = Skeleton::parse(&res) {
                if sk.bones.len() >= 8 {
                    skeleton = Some(sk);
                }
            }
        }
    }
    let need_scan = skeleton.is_none();
    for p in r63.iter().filter(|_| need_scan) {
        if let Ok(res) = load_resource_file(p) {
            if let Ok(Some(sk)) = Skeleton::parse(&res) {
                if sk.bones.len() >= 8 && skeleton.as_ref().map_or(true, |s| sk.bones.len() > s.bones.len()) {
                    skeleton = Some(sk);
                }
            }
        }
    }
    // (the side windows' clips: in every base fragment; the LOD0 one first)
    let mut windows: [Option<WindowClip>; 2] = [None, None];
    let mut cop_lights: Option<CopLights> = None;
    let mut spoiler: Option<BoneClip> = None;
    let mut clamshell: Option<BoneClip> = None;
    let mut needles: [Option<BoneClip>; 2] = [None, None];
    if let Some(sk) = skeleton.as_ref() {
        for f in BASE_FRAGMENTS.iter().rev() {
            if windows.iter().all(|w| w.is_some()) {
                break;
            }
            let Some(p) = r63.iter().find(|p| p.file_name().map_or(false, |n| n.to_string_lossy().eq_ignore_ascii_case(f))) else { continue };
            let Ok(res) = load_resource_file(p) else { continue };
            for (k, n) in ["win_l_open", "win_r_open"].iter().enumerate() {
                if windows[k].is_none() {
                    windows[k] = WindowClip::load(&res, sk, n);
                }
            }
            if spoiler.is_none() {
                spoiler = BoneClip::load(&res, sk, "spoiler_raise");
            }
            if clamshell.is_none() {
                clamshell = BoneClip::load(&res, sk, "clamshell");
            }
            for (k, n) in ["tach", "speedo"].iter().enumerate() {
                if needles[k].is_none() {
                    needles[k] = BoneClip::load(&res, sk, n);
                }
            }
            if cop_lights.is_none() {
                cop_lights = CopLights::load(&res, sk);
                if let Some(c) = cop_lights.as_ref() {
                    log::info!("car {}: cop_lights clip {:.3} s, {} frames, {} lamps", name, c.duration, c.anim.frames, c.lamps.len());
                }
            }
        }
        for (k, w) in windows.iter().enumerate() {
            if let Some(w) = w {
                log::debug!("car {}: window {} clip {:.3} s, {} frames, bone tag {:#06x}, glass drops {:.3}", name, k, w.duration, w.anim.frames, w.tag, (w.delta(w.duration).transform_point3(w.rest_world.w_axis.truncate()) - w.rest_world.w_axis.truncate()).length());
            }
        }
    }
    let mut hubs = skeleton.as_ref().and_then(|s| s.hubs());
    // motorcycles: two hubs on the centre line; the physics rides on a narrow virtual axle pair
    let mut bike = false;
    if hubs.is_none() {
        if let Some([f, r]) = skeleton.as_ref().and_then(|s| s.bike_hubs()) {
            bike = true;
            let w = 0.14;
            hubs = Some([Vec3::new(-w, f.y, f.z), Vec3::new(w, f.y, f.z), Vec3::new(-w, r.y, r.z), Vec3::new(w, r.y, r.z)]);
        }
    }
    // several base fragments = LOD levels; keep the most detailed one
    for (i, p) in parts.iter().enumerate() {
        if p.is_base {
            log::info!("base fragment #{} {:?}: {} bones, {} tris, bbox ({:.2},{:.2},{:.2})..({:.2},{:.2},{:.2})", i, p.file.file_name().unwrap(), p.bones, p.tris, p.min.x, p.min.y, p.min.z, p.max.x, p.max.y, p.max.z);
        }
    }
    if let Some(sk) = skeleton.as_ref() {
        log::info!("car {}: skeleton {} bones, hubs {:?}", name, sk.bones.len(), hubs);
    }
    let mut parts = parts;
    // the three base fragments are LOD levels (LOD0 ~7k tris, LOD1 ~4k, LOD2 = a 54-tri box);
    // keep only the most detailed one
    let best_base = parts.iter().filter(|p| p.is_base).map(|p| p.tris).max().unwrap_or(0);
    for p in parts.iter_mut() {
        if p.is_base && p.tris < best_base {
            p.stock = false;
            p.placed = false;
        }
    }
    let lod_drop: Vec<std::path::PathBuf> = parts.iter().filter(|p| p.is_base && !p.stock).map(|p| p.file.clone()).collect();
    let (mut lod_parts, rest): (Vec<CarPart>, Vec<CarPart>) = parts.into_iter().partition(|p| lod_drop.contains(&p.file));
    let mut parts = rest;
    lod_parts.sort_by_key(|p| std::cmp::Reverse(p.tris));
    // parts borrowed from the parent car must be listed in the edition's own part catalog
    // (the catalog names every mesh the edition uses, e.g. "exh_pipe0_lod_0", "seats_f0_lod_0")
    if parts.iter().any(|p| p.from_parent) {
        let mut catalog: std::collections::HashSet<String> = std::collections::HashSet::new();
        for p in &r19 {
            if let Ok(res) = load_resource_file(p) {
                for n in catalog_names(&res) {
                    catalog.insert(n.trim_end_matches("_lod_0").to_ascii_lowercase());
                }
            }
        }
        if !catalog.is_empty() {
            let mut cn: Vec<&String> = catalog.iter().collect();
            cn.sort();
            log::debug!("catalog: {:?}", cn);
            for p in parts.iter().filter(|p| p.from_parent).take(3) {
                log::debug!("parent part {:?} names {:?}", p.primary, p.names);
            }
            let before = parts.len();
            parts.retain(|p| !p.from_parent || p.names.iter().any(|n| catalog.contains(&n.trim_end_matches("_lod_0").to_ascii_lowercase())));
            log::info!("car {}: dropped {} parent parts not in the edition's catalog ({} catalog names)", name, before - parts.len(), catalog.len());
        }
    }
    // a "_dub" edition's own parts win over the parent's for the same slot (wide doors etc.)
    if parts.iter().any(|p| p.from_parent) {
        let own_slots: std::collections::HashSet<Slot> = parts
            .iter()
            .filter(|p| !p.from_parent && !p.is_base)
            .map(|p| classify_slot(&p.primary, &p.names))
            .filter(|s| !matches!(s, Slot::Unknown | Slot::CarSpace))
            .collect();
        let before = parts.len();
        parts.retain(|p| !(p.from_parent && own_slots.contains(&classify_slot(&p.primary, &p.names))));
        log::info!("car {}: dropped {} parent parts shadowed by the edition's own slots", name, before - parts.len());
    }
    // body volume from the car-space parts (shell/interior)
    let mut body_min = Vec3::splat(f32::INFINITY);
    let mut body_max = Vec3::splat(f32::NEG_INFINITY);
    for p in parts.iter().filter(|p| p.stock && (p.min + p.max).y * 0.5 > 0.12 && p.min.y > -0.2) {
        body_min = body_min.min(p.min);
        body_max = body_max.max(p.max);
    }
    if !body_min.is_finite() {
        body_min = Vec3::new(-0.9, 0.0, -2.3);
        body_max = Vec3::new(0.9, 1.5, 2.3);
    }
    if std::env::var("MCLA_PARTS_DUMP").is_ok() {
        if let Some(sk) = skeleton.as_ref() {
            for (i, b) in sk.bones.iter().enumerate() {
                let t = b.world.w_axis.truncate();
                if t.y > 0.55 && t.z < 0.3 && t.z > -1.4 {
                    log::info!("bone {} tag {} ({:#06x}) at {:.3} {:.3} {:.3}", i, b.tag, b.tag, t.x, t.y, t.z);
                }
            }
        }
    }
    // (exhaust tips are drawn at the rear end's outlet bones, wherever the car's skeleton has a
    // bumper bone or not - the DUB editions have none: `CarAsset::placed_parts_for`)
    let has_outlets = parts.iter().any(|p| !p.sockets.is_empty()) && !mount_old();
    for part in parts.iter_mut() {
        let slot = classify_slot(&part.primary, &part.names);
        // is the part already in car space? (its box overlaps the body volume)
        let center = (part.min + part.max) * 0.5;
        let mut in_car_space = part.is_base || (center.y > 0.12 && part.min.y > -0.2);
        // (a part drawn round its slot bone's origin - its box holds that origin, not the bone - is in the
        // bone's space however high it sits: the 280Z's hoods and intercooler, the Bel Air's and Impala's
        // rear bumpers, the CLK63's spoiler 2 - port's test, the placing itself is the slot bone's)
        if in_car_space && !part.is_base && slot != Slot::CarSpace {
            let tags = if slot == Slot::Spoiler { spoiler_tags(&part.primary) } else { slot_tag(slot).into_iter().collect() };
            if let Some(bp) = skeleton.as_ref().and_then(|sk| tags.iter().find_map(|&t| sk.bone_by_tag(t)).map(|bi| sk.bones[bi].world.w_axis.truncate())) {
                let holds = |q: Vec3, r: f32| part.min.cmple(q + r).all() && part.max.cmpge(q - r).all();
                if holds(Vec3::ZERO, 0.02) && !holds(bp, 0.05) {
                    in_car_space = false;
                }
            }
        }
        let mut t = Mat4::IDENTITY;
        let mut placed = in_car_space || slot == Slot::CarSpace;
        // (the original's binding: the part's instance takes the global of the car skeleton's bone `matrix_index`
        // as its parent, F-14987 - docs/reference/carparts/slot_pass_rule.md; the exhaust pipes are drawn at the
        // outlets instead, their slot 23 is not enabled; the port's slot rules below stay for a part without one)
        let bound = skeleton.as_ref().filter(|_| !part.is_base && !part.primary.to_ascii_lowercase().starts_with("exh_pipe")).and_then(|sk| sk.bones.get(part.matrix_index as usize));
        if let Some(b) = bound {
            t = b.world;
            placed = true;
        } else if !in_car_space {
            if let Some(sk) = skeleton.as_ref() {
                // exact: the slot's global bone id
                // (the add-on gauge - `post_gauge<n>`, a tachometer on a foot - stands on the bone
                // tagged 12783 on top of the dash, right of the dials: reference `g_pg_1`)
                let tags: Vec<u16> = if bike && part.primary.starts_with("armfl") {
                    // The front arm's root is at the origin in its own file; the
                    // bike's inclined steer bone gives the fork its height/rake.
                    vec![18265]
                } else if part.primary.to_ascii_lowercase().starts_with("post_gauge") {
                    // The Bel Air DLC skeleton omits the common gauge mount. Its
                    // authored dash-side bone sits just left of the steering wheel.
                    if name == "vpd_chv_belair_55" { vec![POST_GAUGE_TAG, 16970] }
                    else { vec![POST_GAUGE_TAG] }
                } else if slot == Slot::Spoiler {
                    spoiler_tags(&part.primary)
                } else if slot == Slot::Steer {
                    // Several cars use either of these steering-column tags instead
                    // of the common 18166 (including right-hand-drive Skylines).
                    vec![18166, 9610, 38417]
                } else {
                    slot_tag(slot).into_iter().collect()
                };
                if let Some(bi) = tags.iter().find_map(|&tag| sk.bone_by_tag(tag)).or_else(|| infer_slot_bone(slot, sk)) {
                    t = sk.bones[bi].world;
                    placed = true;
                } else {
                    let cands = slot_candidates(slot, sk);
                    let sill = hubs.map(|h| h.iter().map(|v| v.y).sum::<f32>() / 4.0 * 0.9).unwrap_or(body_min.y + 0.3);
                    if let Some(a) = best_anchor(slot, &cands, part.min, part.max, body_min, body_max, sill) {
                        t = Mat4::from_translation(a);
                        placed = true;
                    }
                }
            }
        }
        part.transform = t;
        part.placed = placed || (has_outlets && part.primary.to_ascii_lowercase().starts_with("exh_pipe"));
        log::debug!("part {:<24} slot {:?} car_space {} placed {} t {:?}", part.primary, slot, in_car_space, placed, t.w_axis.truncate());
    }
    let _ = assets;
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for p in parts.iter().filter(|p| p.stock) {
        min = min.min(p.min);
        max = max.max(p.max);
    }
    log::info!("car {}: {} shaders, {} textures, {} parts ({} stock)", name, shaders.len(), textures.len(), parts.len(), parts.iter().filter(|p| p.stock).count());
    // (the skinned roof's clip, in its own file, on its own skeleton: `skinned_top`, D+84 of the car-parts object, F-26362)
    let skinned_top = parts.iter().filter(|p| roof_part(&p.primary) == Some(2)).max_by_key(|p| p.tris).and_then(|p| {
        let sk = p.skeleton.as_deref()?;
        BoneClip::load(&load_resource_file(&p.file).ok()?, sk, "skinned_top")
    });
    if let (Some(c), Some(t)) = (clamshell.as_ref(), skinned_top.as_ref()) {
        log::info!("car {}: roof clips clamshell {:.3} s ({} bones), skinned_top {:.3} s ({} bones)", name, c.duration, c.bones.len(), t.duration, t.bones.len());
    }
    // (F-70909's slots in its order, FindBone F-59267: the base skeleton first, then the parts' (the bikes' arm parts are
    // alike in every set); each slot's
    // wheel fl / fr / rl / rr. Only a motorcycle's gyro reads it, so only a motorcycle's is kept: its wheels sit
    // on the centre line, the skeleton's hubs give their x)
    let susp_lever = if bike {
        let centre = skeleton.as_ref().and_then(|s| s.bike_hubs());
        let find = |n: &str| skeleton.iter().chain(parts.iter().filter_map(|p| p.skeleton.as_deref()))
            .find_map(|sk| sk.bones.iter().find(|b| b.name == n).map(|b| (b.local, b.world)));
        ["armfl0", "armfr0", "armrl0", "armrr0", "shockfl0", "shockfr0", "shockrl0", "shockrr0", "guiderl0", "guiderr0"].iter().enumerate()
            .find_map(|(i, n)| find(n).map(|b| (i, b)))
            .and_then(|(i, (local, world))| {
                let wheel = if i < 8 { i % 4 } else { i - 6 };
                let w = simtune.as_ref().map(|t| if wheel < 2 { &t.base.wheel_front } else { &t.base.wheel_back })?;
                let x = centre.map(|c| if wheel < 2 { c[0].x } else { c[1].x })?;
                Some(crate::physics::vehsim::SuspLever::new(local, world, w.steering_limit, x, wheel))
            })
    } else { None };
    let rows = |m: Mat4| -> [[f32; 4]; 4] { [m.x_axis.to_array(), m.y_axis.to_array(), m.z_axis.to_array(), m.w_axis.to_array()] };
    let susp_bones = crate::susp_parts::SUSP_BONES.iter().enumerate().filter_map(|(h, n)| {
        let base = skeleton.as_ref().and_then(|s| s.bones.iter().find(|b| b.name == *n)).map(|b| (b.local, b.world));
        let found = base.or_else(|| parts.iter().filter(|p| !p.is_base).find_map(|p| {
            p.skeleton.as_deref().and_then(|s| s.bones.iter().find(|b| b.name == *n)).map(|b| (b.local, p.transform * b.world))
        }));
        found.map(|(local, global)| (h, rows(local), rows(global)))
    }).collect();
    Ok(CarAsset { name, shaders, shaders_parent, textures, parts, lod_parts, min, max, skeleton, hubs, bike, susp_lever, susp_bones, tune, simtune, fit, vehmods, aitune, hull, windows, cop_lights, spoiler, clamshell, skinned_top, needles, damage_layout })
}

/// Display name of a part from its internal names, e.g. "exstPipe05_Borla_single_round"
/// -> "BORLA SINGLE ROUND", "hd00_stk" -> "STOCK", "bumf02" -> "STYLE 2".
pub fn pretty_part(names: &[String], primary: &str) -> String {
    // catalogue codes: <slot code><2 digits>[_<brand and model>]
    const CODES: [&str; 18] = ["hd", "hdwide", "bumf", "bumr", "ss", "splr", "splrwide", "exstpipe", "exstpipes", "side_exst", "seat", "seat_pass", "str", "hl", "tl", "blwr", "widebody", "ic"];
    for n in names {
        if n == primary {
            continue;
        }
        let b = n.as_bytes();
        let Some(pos) = (0..b.len().saturating_sub(1)).find(|&i| b[i].is_ascii_digit() && b[i + 1].is_ascii_digit()) else { continue };
        let code = n[..pos].to_ascii_lowercase();
        if !CODES.contains(&code.as_str()) {
            continue;
        }
        let rest = &n[pos + 2..];
        if rest.is_empty() {
            let k: u32 = n[pos..pos + 2].parse().unwrap_or(0);
            return if k == 0 { "STOCK".to_string() } else { format!("STYLE {}", k) };
        }
        if let Some(r) = rest.strip_prefix('_') {
            let r = r.trim_end_matches("_shared");
            let rl = r.to_ascii_lowercase();
            if rl == "stk" || rl == "stck" {
                return "STOCK".to_string();
            }
            if rl == "dub" {
                return "DUB".to_string();
            }
            return r.replace('_', " ").to_uppercase();
        }
    }
    // "hood_wide0" -> "WIDE", "spoiler3" -> "STYLE 3"
    let digits: String = primary.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<String>().chars().rev().collect();
    let k: u32 = digits.parse().unwrap_or(0);
    if primary.contains("wide") {
        "WIDE BODY".to_string()
    } else if k == 0 {
        "STOCK".to_string()
    } else {
        format!("STYLE {}", k)
    }
}

impl CarAsset {
    /// Display labels matching [`CarAsset::variants`].
    pub fn variant_labels(&self, slot: Slot) -> Vec<String> {
        self.variants(slot)
            .iter()
            .enumerate()
            .map(|(i, v)| {
                if slot == Slot::Spoiler && i == 5 && v.is_empty() { return "NO SPOILER".to_string(); }
                if v.is_empty() { return "STOCK".to_string(); }
                let names = self.parts.iter().filter(|p| &p.primary == v).max_by_key(|p| p.tris).map(|p| p.names.clone()).unwrap_or_default();
                pretty_part(&names, v)
            })
            .collect()
    }

    /// Variant names indexed by the part number in the car's garage file. An empty
    /// entry is a stock part built into the base fragment, with no separate mesh.
    pub fn variants(&self, slot: Slot) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        // (the parts of the garage's other lists - side exhausts `exh_side<n>` beside the tips
        // `exh_pipe<n>` - are chosen by `CarConfig::extra`, never as a variant of the slot)
        let own_list = |p: &CarPart| extra_part(&p.primary).is_some() && !mount_old();
        for p in self.parts.iter().filter(|p| p.placed && classify_slot(&p.primary, &p.names) == slot && !own_list(p)) {
            let name = p.primary.as_str();
            let number = match slot {
                Slot::Body if name.starts_with("fenders") || name.starts_with("pfenders") => Some(0),
                Slot::Body if name.starts_with("widebody") => Some(if p.stock { 0 } else { 1 }),
                Slot::Hood => name.strip_prefix("hood").and_then(|s| s.parse::<usize>().ok()),
                Slot::Spoiler => name.strip_prefix("spoiler").and_then(|s| s.parse::<usize>().ok())
                    .or_else(|| name.strip_prefix("spoiler_b").and_then(|s| s.parse::<usize>().ok())),
                Slot::BumperF => name.strip_prefix("bumper_f").and_then(|s| s.parse::<usize>().ok()),
                Slot::BumperR => name.strip_prefix("bumper_r").and_then(|s| s.parse::<usize>().ok()),
                Slot::Skirts => name.strip_prefix("skirts").and_then(|s| s.parse::<usize>().ok()),
                Slot::Exhaust => name.strip_prefix("exh_pipe").and_then(|s| s.parse::<usize>().ok()),
                Slot::Seats => name.strip_prefix("seats_f").and_then(|s| s.parse::<usize>().ok()),
                _ => None,
            };
            if let Some(i) = number.filter(|i| *i < 32) {
                if v.len() <= i { v.resize(i + 1, String::new()); }
                let old_stock = self.parts.iter().any(|q| q.primary == v[i] && q.stock);
                if v[i].is_empty() || (p.stock && !old_stock)
                    || (slot == Slot::Spoiler && v[i].starts_with("spoiler_b") && !name.starts_with("spoiler_b"))
                    || (p.stock == old_stock && name.ends_with("_stk") && !v[i].ends_with("_stk")) {
                    v[i] = name.to_string();
                }
            }
        }
        // The disc's zero-cost spoiler_5 row occurs on cars with a separate
        // spoiler0, but no spoiler5 fragment. It selects the spoiler-free shell.
        if slot == Slot::Spoiler && v.first().is_some_and(|n| n.starts_with("spoiler0"))
            && v.get(5).is_none() {
            v.resize(6, String::new());
        }
        v
    }

    /// The vehicle is a convertible whose roof moves: it has the skinned roof, `conv_top<n>`
    /// (eight on the disc: Vantage, Mustang '06, Gallardo, SL65, 350Z, Solstice, XLR-V,
    /// Eclipse '09; the Cobra and the Murcielagos have a raised roof part only).
    pub fn has_roof_animation(&self) -> bool {
        self.parts.iter().any(|p| roof_part(&p.primary) == Some(2))
    }

    /// The roof parts `parts_for` leaves out on a convertible whose roof moves (the one at rest it takes is the option's;
    /// the other and the skinned roof are drawn by the roof players' times, F-36938 / F-80163 / F-91671): each kind's
    /// part with the most triangles, placed (`placed_parts_for`). The model holds all three, each its own draw group.
    pub fn roof_rest(&self, cfg: &CarConfig) -> Vec<(&CarPart, Mat4)> {
        if !self.has_roof_animation() {
            return Vec::new();
        }
        let taken: Vec<String> = self.parts_for(cfg).iter().map(|p| p.primary.clone()).collect();
        let mut out: Vec<(&CarPart, Mat4)> = Vec::new();
        for kind in 0..3u8 {
            if let Some(p) = self.parts.iter().filter(|p| p.placed && roof_part(&p.primary) == Some(kind)).max_by_key(|p| p.tris) {
                if !taken.contains(&p.primary) {
                    out.push((p, p.transform));
                }
            }
        }
        out
    }

    /// Parts for a configuration: customisable slots pick their variant, everything else stock; of the body's part
    /// slots only those the original's table for the wide body kit allows ([`kit_allows`]).
    pub fn parts_for(&self, cfg: &CarConfig) -> Vec<&CarPart> {
        let wide = self.wide_kit(cfg);
        let mut v = self.parts_for_any(cfg);
        if !wide_old() {
            v.retain(|p| kit_allows(&p.primary, wide));
        }
        v
    }

    /// The record's wide body kit (+2203, `CarConfig::body` on the BODY row): the body draw F-92759 picks its slot
    /// table by it. A car whose BODY row is the wide body itself (the DUB editions, `widebody00_stk`) has it too.
    pub fn wide_kit(&self, cfg: &CarConfig) -> bool {
        let vs = self.variants(Slot::Body);
        vs.get(cfg.body).or(vs.first()).is_some_and(|n| n.starts_with("widebody"))
    }

    fn parts_for_any(&self, cfg: &CarConfig) -> Vec<&CarPart> {
        let mut chosen: HashMap<String, &CarPart> = HashMap::new();
        let mut want: HashMap<Slot, String> = HashMap::new();
        let fitted_seat = self.variants(Slot::Seats).get(cfg.seats)
            .filter(|name| !name.is_empty()).map(|_| cfg.seats).unwrap_or(0);
        for slot in CUSTOM_SLOTS.iter().copied() {
            if matches!(slot, Slot::Paint | Slot::Wheels) {
                continue;
            }
            let vs = self.variants(slot);
            if !vs.is_empty() {
                want.insert(slot, vs.get(cfg.get(slot)).unwrap_or(&vs[0]).clone());
            }
        }
        let wide_body = want.get(&Slot::Body).is_some_and(|n| n.starts_with("widebody"));
        if wide_body {
            for (slot, prefix) in [(Slot::DoorL, "door_l"), (Slot::DoorR, "door_r")] {
                if let Some(p) = self.parts.iter().find(|p| p.placed && p.primary == format!("{prefix}_widebody"))
                    .or_else(|| self.parts.iter().find(|p| p.placed && p.primary == format!("{prefix}_wide0"))) {
                    want.insert(slot, p.primary.clone());
                }
            }
            // (slots 39 / 40 at the record's index, 0 on every record: the wide table has no hood or spoiler slot of
            // the garage's lists, so the HOOD / SPOILER choice is not drawn with the kit)
            for (slot, primary) in [(Slot::Hood, "hood_wide0"), (Slot::Spoiler, "spoiler_wide0")] {
                if (cfg.get(slot) == 0 || !wide_old()) && self.parts.iter().any(|p| p.placed && p.primary == primary) {
                    want.insert(slot, primary.to_string());
                }
            }
        }
        // (the trunk piece: the body draw F-92759 shows slot 4 `trunk_swap` without the wide
        // body kit and slot 43 `trunk_wide` with it - tables 0x82050D9C / 0x82050DDC at
        // A-85545 - at the record's index, 0 on every car; a car without the piece shows none)
        want.insert(Slot::Trunk, if wide_body { "trunk_wide0" } else { "trunk_swap0" }.to_string());
        // hinge slots that are not customisable (doors, trunk, steering wheel, door interiors)
        // still need exactly one part even when none of the variants carries a stock name
        for slot in [Slot::DoorL, Slot::DoorR, Slot::DoorLInt, Slot::DoorRInt, Slot::Trunk, Slot::Steer, Slot::Hood, Slot::Intercooler, Slot::Body] {
            if want.contains_key(&slot) {
                continue;
            }
            let has_stock = self.parts.iter().any(|p| p.placed && p.stock && classify_slot(&p.primary, &p.names) == slot);
            if !has_stock {
                let vs = self.variants(slot);
                if let Some(first) = vs.first() {
                    want.insert(slot, first.clone());
                }
            }
        }
        let roof_down = cfg.extra.get(ROOF_DOWN).copied().unwrap_or(0) != 0 && self.has_roof_animation();
        for p in self.parts.iter().filter(|p| p.placed && !p.primary.starts_with("occluder")) {
            let slot = classify_slot(&p.primary, &p.names);
            let passenger_seat = p.primary.strip_prefix("seats_p").and_then(|s| s.parse::<usize>().ok());
            // (the convertible roof at rest: raised -> conv_topup, lowered -> conv_topdown where the
            // model has one; the skinned roof is drawn only while it moves - F-36938,
            // F-80163, F-91671. Only a vehicle with the roof's animation lowers it.)
            let take = if let Some(kind) = roof_part(&p.primary) {
                match kind {
                    0 => !roof_down,
                    1 => roof_down,
                    _ => false,
                }
            } else if let Some(index) = passenger_seat {
                index == fitted_seat
            } else if p.primary.to_ascii_lowercase().strip_prefix("intercooler").map_or(false, |r| r.parse::<usize>().is_ok()) {
                // (the intercooler by its switch alone, F-92759: also the stock one, `ic_00_stk` - a car without
                // UseIntercooler draws none, as the original's Solstice set-ups; with it only intercooler<bumper_f>)
                always_on(&p.primary, cfg)
            } else { match (extra_part(&p.primary), want.get(&slot)) {
                // (headlights, taillights, steering wheels, blowers ...: the one of the number chosen)
                (Some((sec, n)), _) => cfg.extra.get(sec).copied().unwrap_or(0) == n,
                (None, Some(name)) => *name == p.primary,
                (None, None) => p.stock || always_on(&p.primary, cfg),
            }};
            if !take {
                continue;
            }
            let e = chosen.entry(p.primary.clone()).or_insert(p);
            if p.tris > e.tris {
                *e = p;
            }
        }
        let mut v: Vec<&CarPart> = chosen.into_values().collect();
        // exactly one base body: the LOD0 fragment (0xf9785b04) when present
        if v.iter().filter(|p| p.is_base).count() > 1 {
            let keep = v
                .iter()
                .filter(|p| p.is_base)
                .max_by_key(|p| (p.primary.contains("f9785b04"), p.tris))
                .map(|p| p.primary.clone());
            v.retain(|p| !p.is_base || Some(&p.primary) == keep.as_ref());
        }
        v.sort_by(|a, b| a.primary.cmp(&b.primary));
        v
    }

    /// The parts of a configuration with where each one is drawn. A part is drawn once at its
    /// own place, but for the exhaust tips (`exh_pipe<n>`: ONE tip, modelled at the origin with
    /// its outlet there and its body along +z): one at every outlet bone of the fitted rear end
    /// - `exh_primary0` / `exh_secondary0` in the skeleton of the rear bumper (or of the wide
    /// body, the fenders, the body itself), turned as the bone is (half a turn about the
    /// vertical on most cars: the tip's body runs forward under the bumper). The outlet bone
    /// stands in for the tip's own root bone (the Murcielago's tips have theirs turned half
    /// round: with both, its half-metre pipes would stand out of the back of the car).
    pub fn placed_parts_for(&self, cfg: &CarConfig) -> Vec<(&CarPart, Mat4)> {
        let parts = self.parts_for(cfg);
        let rank = |p: &CarPart| outlet_rank(p);
        // (F-39836: the tip at `exh_primary0` as the bone stands and at `exh_secondary0` with the
        // bone's x row negated - the mirror image, drawn with the cull mode flipped; vehicles.rs
        // reverses the winding of a mirrored instance)
        let outlets: Vec<Mat4> = if mount_old() {
            Vec::new()
        } else {
            parts.iter().filter(|p| !p.sockets.is_empty()).min_by_key(|p| rank(p)).map(|p| p.sockets.iter().map(|(n, m)| {
                let mirror = if n.starts_with("exh_secondary") { Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)) } else { Mat4::IDENTITY };
                p.transform * *m * mirror
            }).collect()).unwrap_or_default()
        };
        // (a side exhaust fitted - the part byte of slot 24: the side pipes alone, no rear tips)
        let side = cfg.extra.get("side_exhaust").copied().unwrap_or(0) != 0;
        if log::log_enabled!(log::Level::Debug) {
            for p in parts.iter().filter(|p| !p.sockets.is_empty()) {
                log::debug!("exhaust outlets of {} (at {:?}): {:?}", p.primary, p.transform.w_axis.truncate(), p.sockets.iter().map(|(n, m)| (n.as_str(), m.w_axis.truncate(), m.z_axis.truncate())).collect::<Vec<_>>());
            }
        }
        let mut out = Vec::with_capacity(parts.len() + 2);
        for p in parts {
            if side && p.primary.to_ascii_lowercase().starts_with("exh_pipe") {
                continue;
            }
            if !outlets.is_empty() && p.primary.to_ascii_lowercase().starts_with("exh_pipe") {
                let root = p.mesh_bone.first().copied().unwrap_or(Mat4::IDENTITY).inverse();
                out.extend(outlets.iter().map(|m| (p, *m * root)));
            } else {
                out.push((p, p.transform));
            }
        }
        out
    }

    /// The drawn part whose skeleton holds the exhaust outlet bones (see `placed_parts_for`): the tips are
    /// drawn at its bones as they stand, so they move with it (a hanging rear bumper takes them along).
    pub fn outlet_part(&self, cfg: &CarConfig) -> Option<&CarPart> {
        self.parts_for(cfg).into_iter().filter(|p| !p.sockets.is_empty()).min_by_key(|p| outlet_rank(p))
    }

    /// The two places the car's exhaust and nitrous effects come out of, in car space (F-21553), each with whether it
    /// is a bone of the rear bumper (it then moves with that bumper's pose); and whether the first is (H+33: a broken
    /// rear bumper end then stops both effects). The first two `nitro0` bones (F-88325 / F-59267, started by F-20205, name search F-90899):
    /// the base fragment first, then the drawn slots in slot order, each fragment's bones in skeleton order - one part
    /// may give both; else the outlets `exh_primary0` / `exh_secondary0` - the second NOT mirrored here (only the
    /// tip's draw mirrors it). With a side exhaust the bone's own (local, rest) matrix in car space is taken, without
    /// it the bone's global of the car's skeleton (here the part's transform x the bone's world, moved each frame with
    /// a hanging rear bumper by `carfx.rs`).
    pub fn fx_anchors(&self, cfg: &CarConfig) -> (Vec<(Mat4, bool)>, bool) {
        let mut parts = self.parts_for(cfg);
        parts.sort_by_key(|p| outlet_rank(p));
        let side = parts.iter().any(|p| p.primary.to_ascii_lowercase().starts_with("exh_side"));
        let mut nitro: Vec<(Mat4, bool)> = Vec::new();
        for p in &parts {
            if let Some(sk) = p.skeleton.as_deref() {
                let rear = !side && p.primary.to_ascii_lowercase().starts_with("bumper_r");
                for b in sk.bones.iter().filter(|b| b.name.eq_ignore_ascii_case("nitro0")) {
                    nitro.push((if side { b.local } else { p.transform * b.world }, rear));
                }
            }
        }
        if nitro.len() >= 2 {
            nitro.truncate(2);
            let first = nitro[0].1;
            return (nitro, first);
        }
        let Some(o) = self.outlet_part(cfg) else { return (Vec::new(), false) };
        let rear = o.primary.to_ascii_lowercase().starts_with("bumper_r");
        let find = |pre: &str| o.sockets.iter().find(|(n, _)| n.starts_with(pre)).map(|(_, m)| (o.transform * *m, rear));
        (["exh_primary", "exh_secondary"].iter().filter_map(|n| find(n)).collect(), rear)
    }

    /// Stock parts, de-duplicated by primary name (highest triangle count wins = LOD0).
    pub fn stock_parts(&self) -> Vec<&CarPart> {
        let mut best: HashMap<&str, &CarPart> = HashMap::new();
        for p in self.parts.iter().filter(|p| p.stock && p.placed && !p.primary.starts_with("occluder")) {
            let e = best.entry(p.primary.as_str()).or_insert(p);
            if p.tris > e.tris {
                *e = p;
            }
        }
        let mut v: Vec<&CarPart> = best.into_values().collect();
        v.sort_by(|a, b| a.primary.cmp(&b.primary));
        v
    }
}

/// Parts that belong on every car although their names carry no stock marker: the raised
/// convertible roof, suspension arms / shocks / axles (the whole rear end of a bike), and
/// the lower valances that go with the stock bumpers.
fn always_on(primary: &str, cfg: &CarConfig) -> bool {
    let p = primary.to_ascii_lowercase();
    if p.starts_with("conv_topup") || p.starts_with("shockrr") || p.starts_with("shockfr") || p.starts_with("axle") {
        return true;
    }
    if p.starts_with("armrl") || p.starts_with("armrr") || p.starts_with("armfl") || p.starts_with("armfr") {
        return true;
    }
    // (the intercooler: fitted by its own switch, and the model is the front bumper's number -
    // the set-part mirrors the bumper's byte into the intercooler's, F-66380; the body
    // draw shows slot 5 when UseIntercooler is set, F-92759 at A-73586)
    if let Some(n) = p.strip_prefix("intercooler").and_then(|r| r.parse::<usize>().ok()) {
        return cfg.extra.get("intercooler").copied().unwrap_or(0) != 0 && n == cfg.get(Slot::BumperF);
    }
    if p.starts_with("subbumf") {
        return cfg.get(Slot::BumperF) == 0;
    }
    if p.starts_with("subbumr") {
        return cfg.get(Slot::BumperR) == 0;
    }
    false
}

/// Load a shared drawable (rims, tires, brakes, props) with its own shader group.
pub struct SimpleModel {
    pub shaders: Vec<Shader>,
    pub textures: HashMap<u32, Texture>,
    pub meshes: Vec<(Mesh, u16)>,
    pub min: Vec3,
    pub max: Vec3,
}

pub fn load_simple(path: &Path, shared_textures: Option<&Dictionary>) -> Result<SimpleModel> {
    let res = load_resource_file(path)?;
    let d = Drawable::parse(&res)?;
    let rd = Rd::new(&res);
    let mut textures = HashMap::new();
    for (h, o) in &d.texture_offsets {
        if let Ok(t) = Texture::parse(&rd, *o) {
            textures.insert(*h, t);
        }
    }
    let _ = shared_textures;
    let mut meshes = Vec::new();
    let mut mn = Vec3::splat(f32::INFINITY);
    let mut mx = Vec3::splat(f32::NEG_INFINITY);
    for m in d.models {
        for (mesh, si) in m.parts {
            let (a, b) = mesh.bbox();
            mn = mn.min(a);
            mx = mx.max(b);
            meshes.push((mesh, si));
        }
    }
    Ok(SimpleModel { shaders: d.shader_group.shaders, textures, meshes, min: mn, max: mx })
}

#[cfg(test)]
mod tests {
    /// the cruiser's cop_lights clip takes the channel sampler (one block, four channels per pivot), and how far that moves
    /// the pivots from the loaded keys' lerp (the earlier path) over two loops at 60 Hz
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn cop_lights_take_the_channel_sampler() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let car = super::load_car(&assets, &std::path::Path::new(&dir).join("resources/vehicle/vp_chv_police_96")).unwrap();
        let cl = car.cop_lights.expect("cop lights");
        use mcla_formats::rage::anim::KIND_ROTATION;
        let mut worst = 0.0f32;
        for (i, l) in cl.lamps.iter().enumerate() {
            let tr = cl.anim.track(KIND_ROTATION, l.0).expect("pivot track");
            assert!(!tr.chans.is_empty() && tr.flags & 0xF0 == 0x10 && tr.chans.len() >= 4, "lamp {i}");
            for k in 0..40 {
                let t = (k as f32 / 60.0).rem_euclid(cl.duration);
                let last = (cl.anim.frames - 1) as f32;
                let old = tr.data.rot((last / cl.duration * t).clamp(0.0, last));
                let (_, new, _) = (cl.lamps[i].1.inverse() * cl.pivot_at(i, t)).to_scale_rotation_translation();
                worst = worst.max(old.angle_between(new).to_degrees());
            }
        }
        println!("cop lights: {} lamps, worst angle new vs old {worst:.5} deg", cl.lamps.len());
        assert!(worst < 0.1); // (0.056 deg on the disc's clip, 2026-11-08)
    }

    #[test]
    fn clip_time_matches_the_original() {
        // tools/clip_time_reference.py: F-50482 (round 0) on 6,000 cases - the time it hands to the sampler, bit for bit
        let mut n = 0;
        for l in include_str!("testdata/clip_time_ref.txt").lines() {
            let (a, b) = l.split_once(" | ").unwrap();
            let v: Vec<u32> = a.split_whitespace().map(|x| x.parse().unwrap()).collect();
            let got = super::clip_time(v[0] as usize, f32::from_bits(v[1]), f32::from_bits(v[2]));
            assert_eq!(got.to_bits(), b.parse::<u32>().unwrap(), "{l}");
            n += 1;
        }
        assert_eq!(n, 6000);
    }

    /// every car, traffic or not, takes its textures from its `<car>.xtp` (F-39685 / F-70899);
    /// a traffic car holds no texture besides the .xtp's
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn textures_from_the_xtp() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut checked = 0;
        for e in std::fs::read_dir(&root).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let tp = e.path().join(format!("{:#010x}.r83", mcla_formats::hash::joaat(&format!("{name}.xtp"))));
            if !tp.is_file() || name.ends_with("_dub") {
                continue;
            }
            let res = super::load_resource_file(&tp).unwrap();
            let d = super::Drawable::parse(&res).unwrap();
            let rd = super::Rd::new(&res);
            let car = super::load_car(&assets, &e.path()).unwrap();
            for (h, o) in &d.texture_offsets {
                let want = super::Texture::parse(&rd, *o).unwrap();
                let got = car.textures.get(h).unwrap_or_else(|| panic!("{name}: {h:#010x} missing"));
                assert_eq!((got.width, got.height), (want.width, want.height), "{name}: {h:#010x}");
            }
            if name.starts_with("va_") {
                assert_eq!(car.textures.len(), d.texture_offsets.len(), "{name}");
            }
            checked += 1;
        }
        assert!(checked > 100, "{checked}");
    }

    /// The body draw's two slot tables (F-92759) as the executable has them, and what they do with the wide body kit:
    /// on the R8 the kit draws widebody0 and its own hood / spoiler / doors and none of the stock body's bumpers,
    /// skirts, lights; without it none of the wide pieces. The image check runs where `work/2026-10-10/original-image.bin`
    /// (the executable's image from its load address) is.
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn wide_kit_slot_tables() {
        let image = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../work/2026-10-10/original-image.bin");
        if let Ok(d) = std::fs::read(&image) {
            // (the normal table the gate at A-85545 reads, as an offset into the image)
            let at = 0x50D9Cusize;
            assert_eq!(&d[at..at + 55], &super::SLOT_TABLE_NORMAL[..]);
            assert_eq!(&d[at + 0x40..at + 0x40 + 55], &super::SLOT_TABLE_WIDE[..]);
        }
        assert_eq!(super::original_slot("hood_wide0"), Some(40));
        assert_eq!(super::original_slot("hood2"), Some(2));
        assert_eq!(super::original_slot("door_l_int0"), Some(47));
        assert_eq!(super::original_slot("door_r_widebody"), Some(42));
        assert_eq!(super::original_slot("fenders00_stk"), Some(7));
        assert_eq!(super::original_slot("interior_door_l"), None);
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let car = super::load_car(&assets, &std::path::Path::new(&dir).join("resources/vehicle/vp_aud_r8_08")).unwrap();
        let names = |body: usize, hood: usize| -> Vec<String> {
            let mut cfg = super::CarConfig::default();
            cfg.body = body;
            cfg.hood = hood;
            car.parts_for(&cfg).iter().map(|p| p.primary.clone()).collect()
        };
        let wide = names(1, 2);
        for n in ["widebody0", "hood_wide0", "spoiler_wide0", "door_l_widebody", "door_r_widebody"] {
            assert!(wide.contains(&n.to_string()), "{n} in {wide:?}");
        }
        for n in ["fenders0", "hood2", "bumper_f0", "bumper_r0", "headlight0", "taillight0", "skirts0", "subbumf0", "subbumr0"] {
            assert!(!wide.contains(&n.to_string()), "{n} in {wide:?}");
        }
        let normal = names(0, 2);
        assert!(normal.contains(&"hood2".to_string()) && normal.contains(&"taillight0".to_string()), "{normal:?}");
        assert!(!normal.iter().any(|n| super::original_slot(n).is_some_and(|s| (38..44).contains(&s))), "{normal:?}");
    }

    /// The skinned roof's skeleton in motion against the original (docs/reference/carparts/roof_fold_rule.md, "Checks"):
    /// `MCLA_ROOF_REF` = lines `top_time bone x y z`, each bone's place in the root bone's space as the recomp's slot-0
    /// crSkeleton held it while the roof folded (work/carparts2/roof/roof.py); `MCLA_ROOF_CAR` the car. Prints the largest
    /// distance per bone and over all.
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc and MCLA_ROOF_REF"]
    fn skinned_top_matches_a_recording() {
        use glam::{Mat4, Vec3};
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let refp = std::env::var("MCLA_ROOF_REF").expect("MCLA_ROOF_REF");
        let name = std::env::var("MCLA_ROOF_CAR").unwrap_or_else(|_| "vp_nsn_350z_06".into());
        let assets = crate::assets::Assets::new(&dir);
        let car = super::load_car(&assets, &std::path::Path::new(&dir).join("resources/vehicle").join(&name)).unwrap();
        let top = car.skinned_top.as_ref().expect("skinned_top");
        let part = car.parts.iter().filter(|p| super::roof_part(&p.primary) == Some(2)).max_by_key(|p| p.tris).unwrap();
        let sk = part.skeleton.as_deref().unwrap();
        let mut worst = vec![0.0f32; sk.bones.len()];
        let (mut n, mut at) = (0, (0.0f32, 0usize));
        let text = std::fs::read_to_string(&refp).unwrap();
        let mut cache: Option<(f32, Vec<Mat4>)> = None;
        for l in text.lines() {
            let v: Vec<f32> = l.split_whitespace().map(|x| x.parse().unwrap()).collect();
            let (t, k, want) = (v[0], v[1] as usize, Vec3::new(v[2], v[3], v[4]));
            if cache.as_ref().map_or(true, |c| c.0 != t) {
                let d = top.deltas(t);
                let world: Vec<Mat4> = (0..sk.bones.len()).map(|b| top.bones.iter().position(|&x| x == b).map_or(sk.bones[b].world, |j| d[j] * sk.bones[b].world)).collect();
                cache = Some((t, world));
            }
            let w = &cache.as_ref().unwrap().1;
            let got = (w[0].inverse() * w[k]).w_axis.truncate();
            let e = got.distance(want);
            if std::env::var("MCLA_ROOF_BONE").ok().and_then(|b| b.parse::<usize>().ok()) == Some(k) {
                println!("t {t:.4} frame {:.3} bone {k} port {got:?} original {want:?} off {e:.4}", t / top.duration * (top.anim.frames.max(1) - 1) as f32);
            }
            if e > worst[k] {
                worst[k] = e;
            }
            if e > worst.iter().cloned().fold(0.0, f32::max) - 1e-9 && e >= at.0 {
                at = (e, k);
            }
            n += 1;
        }
        for (k, e) in worst.iter().enumerate() {
            println!("bone {k} ({}): worst {:.4} m", sk.bones[k].name, e);
        }
        println!("{name}: {n} bone places, worst {:.4} m on bone {}", at.0, at.1);
    }

    /// The convertible roof's two clips (docs/reference/carparts/roof_fold_rule.md): on the eight convertibles both are
    /// there; at clip time 0 neither moves a bone; the skinned roof posed as the port poses it (`roof_vertex_bones`,
    /// `roof_bone_deltas`, `skin_vertex`) lies at 0 where the raised roof lies and at the end where the folded one does
    /// (the Mustang: the one car with a folded part).
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn roof_fold_poses() {
        use glam::{Mat4, Vec3};
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let bbox = |part: &super::CarPart, pose: Option<(&super::BoneClip, f32)>| -> (Vec3, Vec3) {
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            let nb = part.skeleton.as_ref().map_or(1, |s| s.bones.len());
            let by_bone = pose.map(|(top, t)| super::roof_bone_deltas(top, part.transform, nb, t));
            for (mi, (mesh, _)) in part.meshes.iter().enumerate() {
                let xf = part.transform * part.mesh_bone.get(mi).copied().unwrap_or(Mat4::IDENTITY);
                let skin = super::roof_vertex_bones(part, mi);
                for (vi, p) in mesh.positions.iter().enumerate() {
                    let mut q = xf.transform_point3(*p);
                    if let (Some(bb), Some(sk)) = (by_bone.as_ref(), skin.as_ref()) {
                        q = super::skin_vertex(bb, q, Vec3::Y, sk[vi].0, sk[vi].1).0;
                    }
                    lo = lo.min(q);
                    hi = hi.max(q);
                }
            }
            (lo, hi)
        };
        let ident = |m: &Mat4| m.to_cols_array().iter().zip(Mat4::IDENTITY.to_cols_array()).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        for name in ["vp_am_vantage_07", "vp_frd_mustang_06", "vp_lam_gallardo_06", "vp_mbz_sl65_07", "vp_nsn_350z_06", "vp_pon_solstice_06", "vpd_cad_xlrv_08", "vpd_mit_eclipse_09"] {
            let car = super::load_car(&assets, &root.join(name)).unwrap();
            let cl = car.clamshell.as_ref().expect("clamshell");
            let Some(top) = car.skinned_top.as_ref() else {
                let f: Vec<(String, Vec<String>, usize)> = car.parts.iter().filter(|p| p.file.to_string_lossy().contains("62e22e9a")).map(|p| (p.primary.clone(), p.names.iter().take(8).cloned().collect(), p.tris)).collect();
                panic!("{name}: no skinned_top; the roof file's parts {f:?}");
            };
            let c0 = cl.deltas(0.0).iter().map(ident).fold(0.0f32, f32::max);
            let t0 = top.deltas(0.0).iter().map(ident).fold(0.0f32, f32::max);
            let kind = |k: u8| car.parts.iter().filter(|p| p.placed && super::roof_part(&p.primary) == Some(k)).max_by_key(|p| p.tris);
            let skin = kind(2).expect("conv_top");
            let (a0, b0) = bbox(skin, Some((top, 0.0)));
            let (a1, b1) = bbox(skin, Some((top, top.duration)));
            let up = kind(0).map(|p| bbox(p, None));
            let down = kind(1).map(|p| bbox(p, None));
            println!("{name}: clamshell {:.2} s {} bones, at 0 off rest {c0:.2e}; skinned_top {:.2} s {} bones, at 0 off rest {t0:.2e}", cl.duration, cl.bones.len(), top.duration, top.bones.len());
            println!("   skinned at 0 {:?}..{:?}  raised {:?}", a0, b0, up);
            println!("   skinned at end {:?}..{:?}  folded {:?}", a1, b1, down);
            let off = |(a, b): (Vec3, Vec3), (c, d): (Vec3, Vec3)| (a - c).abs().max_element().max((b - d).abs().max_element());
            assert!(c0 < 1e-3, "{name}: clamshell frame 0 {c0}");
            // (the Eclipse '09's clip sets its bone 1 0.18 m off the rest at frame 0, bone 2 back by as much: the disc's)
            if name != "vpd_mit_eclipse_09" {
                assert!(t0 < 1e-3, "{name}: skinned_top frame 0 {t0}");
                assert!(off((a0, b0), up.unwrap()) < 1e-3, "{name}: the skinned roof at 0 is not the raised one");
            }
            if let Some(d) = down {
                assert!(off((a1, b1), d) < 0.025, "{name}: the skinned roof at the end is not the folded one");
            }
        }
    }

    /// The dashboard needles (docs/reference/carparts/gauge_needles_rule.md): where the base fragments have `tach` /
    /// `speedo`, the clip has 30 L + 1 frames; prints the needle bone's turn at frame 0 and at a few values.
    /// The light set's bone tables (F-70785 -> F-27051, made by F-10977; 19 kinds of 8 each, F-36859): each kind takes the
    /// bones named exactly `<kind>0`, base skeleton first, then the fitted parts. Scans every part file of every car: the
    /// bones whose name is a lamp kind with another number, and the most bones of one kind a car's part files hold.
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn lamp_bone_names() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut cars: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        cars.sort();
        const KINDS: [&str; 14] = ["glowbrake", "glowtail", "glowsignal", "glowhead", "glowhigh", "glowreverse", "glowfog", "glowthirdbrake", "coplightred", "coplightblue", "signalfrontleft", "signalfrontright", "signalrearleft", "signalrearright"];
        let (mut odd, mut most) = (Vec::new(), (0usize, String::new()));
        for p in cars {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Ok(car) = super::load_car(&assets, &p) else { continue };
            let mut seen = std::collections::HashSet::new();
            let mut count = [0usize; 14];
            let mut per_part: Vec<(String, [usize; 14])> = Vec::new();
            for pt in &car.parts {
                if !seen.insert(pt.primary.clone()) {
                    continue;
                }
                let Some(sk) = pt.skeleton.as_deref() else { continue };
                let mut c = [0usize; 14];
                for b in &sk.bones {
                    let n = b.name.to_ascii_lowercase();
                    let stem = n.trim_end_matches(|c: char| c.is_ascii_digit());
                    if let Some(k) = KINDS.iter().position(|k| *k == stem) {
                        if n != format!("{stem}0") {
                            odd.push(format!("{name} {} {n}", pt.primary));
                        } else {
                            c[k] += 1;
                        }
                    }
                }
                for k in 0..14 {
                    count[k] += c[k];
                }
                per_part.push((pt.primary.clone(), c));
            }
            // (a car fits one part of each slot: the most it can carry is the base's plus each slot's largest - a slot is
            // the part's name less its number)
            let _ = count;
            for k in 0..14 {
                let mut slot: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                for (pn, c) in &per_part {
                    let key = pn.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
                    let e = slot.entry(key).or_default();
                    *e = (*e).max(c[k]);
                }
                let fit: usize = slot.values().sum();
                if fit > most.0 {
                    most = (fit, format!("{name} {}", KINDS[k]));
                }
                if fit > 8 {
                    let parts: Vec<String> = slot.iter().filter(|p| *p.1 > 0).map(|p| format!("{}:{}", p.0, p.1)).collect();
                    println!("over 8: {name} {} {} in {}", KINDS[k], fit, parts.join(" "));
                }
            }
        }
        println!("other numbers: {} {:?}", odd.len(), odd.iter().take(20).collect::<Vec<_>>());
        println!("most of one kind on a fitted car: {} ({})", most.0, most.1);
    }

    /// The four motorcycles' disc tunes as shipped (mcCarModelTune +120 .. +132, +201 .. +204 of their `.r50`).
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn bike_rotor_tunes() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        use mcla_formats::rage::simtune::BikeRotors;
        let want = [
            ("vp_duc_999r_06", [1.0, 0.8], [0.0, 0.0], [true, true, false, true]),
            ("vp_duc_monster_s4r_07", [1.0, 0.8], [0.0, -0.063], [true, true, true, false]),
            ("vp_kaw_ninja_zx14_06", [1.0, 0.85], [0.0, 0.0], [true, true, false, true]),
            ("vpd_duc_1098_07", [0.98, 0.88], [0.003, -0.15], [true, true, false, true]),
        ];
        for (n, size, offset, has) in want {
            let car = super::load_car(&assets, &std::path::Path::new(&dir).join("resources/vehicle").join(n)).unwrap();
            assert!(car.bike, "{n}");
            assert_eq!(car.simtune.as_ref().and_then(|s| s.rotor), Some(BikeRotors { size, offset, has }), "{n}");
        }
    }

    /// The light set's +24 side (F-27051 / F-75563: 1 for a lamp bone of the part in slot 6 bumper_f, 2 in slot 3
    /// bumper_r): the glow list's name rule (`vehicles.rs`, `bumper_f*` / `bumper_r*`) gives every disc part the slot
    /// the part loader gives it, and bumper parts with lamp bones exist (their glows go out with a broken end).
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn bumper_lamp_sides() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut cars: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        cars.sort();
        let (mut front, mut rear, mut wrong) = (Vec::new(), Vec::new(), Vec::new());
        for p in cars {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Ok(car) = super::load_car(&assets, &p) else { continue };
            let mut seen = std::collections::HashSet::new();
            for pt in car.parts.iter().filter(|pt| !pt.is_base) {
                if !seen.insert(pt.primary.clone()) {
                    continue;
                }
                let Some(sk) = pt.skeleton.as_deref() else { continue };
                let lamps = sk.bones.iter().filter(|b| crate::vehicles::glow_bone_kind_pub(&b.name.to_ascii_lowercase()).is_some()).count();
                if lamps == 0 {
                    continue;
                }
                let pn = pt.primary.to_ascii_lowercase();
                let by_name = if pn.starts_with("bumper_f") { 1 } else if pn.starts_with("bumper_r") { 2 } else { 0 };
                let by_slot = match super::classify_slot(&pt.primary, &pt.names) {
                    super::Slot::BumperF => 1,
                    super::Slot::BumperR => 2,
                    _ => 0,
                };
                if by_name != by_slot {
                    wrong.push(format!("{name} {} name {by_name} slot {by_slot}", pt.primary));
                }
                match by_name {
                    1 => front.push(format!("{name} {} x{lamps}", pt.primary)),
                    2 => rear.push(format!("{name} {} x{lamps}", pt.primary)),
                    _ => {}
                }
            }
        }
        println!("front bumper parts with lamps: {} {:?}", front.len(), front.iter().take(12).collect::<Vec<_>>());
        println!("rear bumper parts with lamps: {} {:?}", rear.len(), rear.iter().take(12).collect::<Vec<_>>());
        assert!(wrong.is_empty(), "{wrong:?}");
        assert!(!front.is_empty() || !rear.is_empty());
    }

    /// The traffic models' own wheel bones (`wheel_0` .. `wheel_5`): each one's hub, for the models with more than four. (Of
    /// the 41 va_ models one has six, the semi cab: all six hubs at y 0x3f129079 - its second rear axle rolls as the first,
    /// F-37033, bit for bit.)
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn own_wheel_hubs() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut cars: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        cars.sort();
        for p in cars {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if !name.starts_with("va_") {
                continue;
            }
            let Ok(car) = super::load_car(&assets, &p) else { continue };
            let mut hubs: [Option<glam::Vec3>; 6] = [None; 6];
            for pt in car.parts.iter().filter(|pt| pt.is_base) {
                for (k, w) in pt.mesh_wheel.iter().enumerate() {
                    if let Some(i) = *w {
                        hubs[i] = Some(pt.mesh_bone[k].w_axis.truncate());
                    }
                }
            }
            let n = hubs.iter().filter(|h| h.is_some()).count();
            if n > 4 {
                let f = |h: Option<glam::Vec3>| h.map_or("-".to_string(), |h| format!("({:.4} {:.6} {:.4}) {:08x}", h.x, h.y, h.z, h.y.to_bits()));
                println!("{name} {n}: {}", hubs.iter().map(|h| f(*h)).collect::<Vec<_>>().join(" | "));
            }
        }
    }

    /// Which part files carry the pop-up headlights' `light_flip` / the stereo's `stereo_open` (played by the controllers
    /// D+672 / D+768 on the part's own skeleton, F-75243).
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn part_clips() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut cars: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        cars.sort();
        for p in cars {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Ok(car) = super::load_car(&assets, &p) else { continue };
            let mut seen = std::collections::HashSet::new();
            for pt in car.parts.iter() {
                if !seen.insert(pt.file.clone()) {
                    continue;
                }
                let Ok(res) = super::load_resource_file(&pt.file) else { continue };
                for clip in ["light_flip", "stereo_open"] {
                    let Some(a) = mcla_formats::rage::anim::animation_by_name(&res, clip) else { continue };
                    let on = pt.skeleton.as_ref().and_then(|sk| super::BoneClip::load(&res, sk, clip)).map(|c| (c.bones.len(), pt.mesh_tag.iter().any(|&t| pt.skeleton.as_ref().unwrap().bone_by_tag(t).is_some_and(|b| c.bones.contains(&b)))));
                    println!("{name} {} base {} {clip} {:.4} s {} frames {} tracks, own skeleton (bones, mesh on them) {on:?}", pt.primary, pt.is_base, a.duration, a.frames, a.tracks.len());
                    if let Some(c) = pt.skeleton.as_ref().and_then(|sk| super::BoneClip::load(&res, sk, clip)) {
                        let turn = |t: f32| c.deltas(t).iter().map(|d| {
                            let (_, r, tr) = d.to_scale_rotation_translation();
                            format!("{:.1}deg/{:.3}m", r.to_axis_angle().1.to_degrees(), tr.length())
                        }).collect::<Vec<_>>().join(" ");
                        println!("    t=0: {}\n    t=end: {}", turn(0.0), turn(c.duration));
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn needle_clips() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let assets = crate::assets::Assets::new(&dir);
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut cars: Vec<_> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        cars.sort();
        let only = std::env::var("MCLA_NEEDLE_CAR").ok();
        let (mut with, mut total, mut upgrades) = (0, 0, 0);
        for p in cars {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
                continue;
            }
            let Ok(car) = super::load_car(&assets, &p) else { continue };
            total += 1;
            if car.needles.iter().any(|n| n.is_some()) {
                with += 1;
            }
            for (k, n) in car.needles.iter().enumerate() {
                let Some(cl) = n else { continue };
                assert_eq!(cl.anim.frames as f32, (cl.duration * 30.0).round() + 1.0, "{name} needle {k}");
                let ang = |t: f32| {
                    let (_, r, _) = cl.deltas(t)[0].to_scale_rotation_translation();
                    let (ax, a) = r.to_axis_angle();
                    (ax, a.to_degrees())
                };
                let steps: Vec<String> = [0.0f32, 10.0, 20.0, 40.0, 80.0].iter().map(|&v| format!("{v}:{:.1}", ang(crate::vehicles::needle_time(cl.duration, v, false)).1)).collect();
                println!("{name} {} {:.4} s {} frames, {} bones, frame-0 turn {:?}; value->deg {}", ["tach", "speedo"][k], cl.duration, cl.anim.frames, cl.bones.len(), ang(0.0), steps.join(" "));
                // (the needle is drawn: a base mesh on a moved bone, or a part hung on one)
                let sk = car.skeleton.as_ref().unwrap();
                let hung = car.parts.iter().any(|pt| if pt.is_base {
                    pt.mesh_tag.iter().any(|&t| sk.bone_by_tag(t).is_some_and(|b| cl.bones.contains(&b)))
                } else {
                    cl.bones.contains(&(pt.matrix_index as usize))
                });
                if !hung {
                    println!("{name} {}: NO MESH on the needle's bones", ["tach", "speedo"][k]);
                }
            }
            // (the add-on gauge: `tach_upgrade` of the post_gauge part's own file on its own skeleton, a mesh on its bone)
            for pt in car.parts.iter().filter(|pt| pt.primary.to_ascii_lowercase().starts_with("post_gauge")) {
                let Some(psk) = pt.skeleton.as_ref() else { continue };
                let res = super::load_resource_file(&pt.file).unwrap();
                let Some(cl) = super::BoneClip::load(&res, psk, "tach_upgrade") else {
                    println!("{name} {}: no tach_upgrade", pt.primary);
                    continue;
                };
                upgrades += 1;
                let (_, r, _) = cl.deltas(0.0)[0].to_scale_rotation_translation();
                assert!(r.to_axis_angle().1.to_degrees() < 0.05, "{name} {}", pt.primary);
                let hung = pt.mesh_tag.iter().any(|&t| psk.bone_by_tag(t).is_some_and(|b| cl.bones.contains(&b)));
                println!("{name} {} tach_upgrade {:.4} s {} frames, {} bones, mesh on it {hung}", pt.primary, cl.duration, cl.anim.frames, cl.bones.len());
            }
        }
        println!("{with} of {total} cars have needle clips, {upgrades} add-on gauges with theirs");
    }

    /// Build a synthetic big-endian `MCLR` vehicle `.r50` in memory (no game data) with `vehSim`,
    /// optional `vehGyro`, `vehModel`, and optional unnamed `VehTune` engine/gear table.
    fn build_synth_r50(size: [f32; 3], inertia: [f32; 3], fender_edge: [f32; 4], gears: &[f32], include_gyro: bool) -> Vec<u8> {
        let mut buf = vec![0u8; 0x1000];
        let put_u32 = |b: &mut [u8], o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_be_bytes());
        let put_f32 = |b: &mut [u8], o: usize, v: f32| put_u32(b, o, v.to_bits());
        let put_ptr = |b: &mut [u8], o: usize, target: usize| put_u32(b, o, 0x5000_0000 | target as u32);
        let put_str = |b: &mut [u8], o: usize, s: &str| {
            b[o..o + s.len()].copy_from_slice(s.as_bytes());
            b[o + s.len()] = 0;
        };

        let s_name = 0x900;
        let s_sim = 0x920;
        let s_gyro = 0x930;
        let s_model = 0x940;
        put_str(&mut buf, s_name, "vp_nsn_gtr_08_base");
        put_str(&mut buf, s_sim, "vehSim");
        put_str(&mut buf, s_gyro, "vehGyro");
        put_str(&mut buf, s_model, "vehModel");

        let wf = 0x500;
        let wb = 0x580;
        let eng = 0x600;
        let tr = 0x680;
        let sim = 0x100;
        let gyro = 0x300;
        let model = 0x400;
        let vt = 0x700;

        // vehWheelTune front / back
        for w in [wf, wb] {
            put_f32(&mut buf, w + 4, 0.30);
            put_f32(&mut buf, w + 8, 0.25);
            put_f32(&mut buf, w + 116, 2.5);
            put_f32(&mut buf, w + 120, 2.3);
        }
        // vehEngineTune
        put_f32(&mut buf, eng + 4, 480.0);
        put_f32(&mut buf, eng + 8, 800.0);
        put_f32(&mut buf, eng + 12, 6400.0);
        put_f32(&mut buf, eng + 16, 7000.0);
        // vehTransTune
        put_u32(&mut buf, tr, 8);
        put_f32(&mut buf, tr + 4, 30.0);
        put_f32(&mut buf, tr + 8, 35.0);
        put_f32(&mut buf, tr + 12, 195.0);
        // vehSim
        put_ptr(&mut buf, sim + 4, s_name);
        put_ptr(&mut buf, sim + 8, s_sim);
        for (i, &v) in size.iter().enumerate() {
            put_f32(&mut buf, sim + 64 + i * 4, v);
        }
        for (i, &v) in inertia.iter().enumerate() {
            put_f32(&mut buf, sim + 80 + i * 4, v);
        }
        put_f32(&mut buf, sim + 112, 1740.0);
        put_u32(&mut buf, sim + 132, 2);
        put_ptr(&mut buf, sim + 136, wf);
        put_ptr(&mut buf, sim + 140, wb);
        put_ptr(&mut buf, sim + 144, eng);
        put_ptr(&mut buf, sim + 148, tr);
        // vehGyro
        put_ptr(&mut buf, gyro + 4, s_name);
        put_ptr(&mut buf, gyro + 8, s_gyro);
        put_f32(&mut buf, gyro + 24, 1.0);
        // vehModel
        put_ptr(&mut buf, model + 4, s_name);
        put_ptr(&mut buf, model + 8, s_model);
        for (i, &v) in fender_edge.iter().enumerate() {
            put_f32(&mut buf, model + 88 + i * 4, v);
        }

        // Root pointer table at +0x50
        let mut slot = 0x50;
        put_ptr(&mut buf, slot, sim);
        slot += 4;
        if include_gyro {
            put_ptr(&mut buf, slot, gyro);
            slot += 4;
        }
        put_ptr(&mut buf, slot, model);
        slot += 4;
        if !gears.is_empty() {
            put_f32(&mut buf, vt, 85.0);
            put_f32(&mut buf, vt + 44, 3.2);
            for (i, &g) in gears.iter().enumerate() {
                put_f32(&mut buf, vt + 48 + i * 4, g);
            }
            put_ptr(&mut buf, slot, vt);
        }

        let mut out = Vec::with_capacity(16 + buf.len());
        out.extend_from_slice(b"MCLR");
        out.extend_from_slice(&50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(buf.len() as u32).to_le_bytes());
        out.extend_from_slice(&buf);
        out
    }

    fn parse_mclr(bytes: &[u8]) -> mcla_formats::rsc::Resource {
        let data = bytes[16..].to_vec();
        let vs = data.len();
        mcla_formats::rsc::Resource { rtype: 50, flags: 0, virtual_size: vs, physical_size: 0, data }
    }

    #[test]
    fn template_tune_detection() {
        // Disc-style unfilled template: zero size and inertia.
        let tpl_zero = build_synth_r50([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0; 4], &[], true);
        assert!(super::is_template_tune(&parse_mclr(&tpl_zero)));

        // Non-zero size, zero inertia: still rejected as template.
        let tpl_inertia = build_synth_r50([1.9, 1.37, 4.65], [0.0, 0.0, 0.0], [0.95, 1.0, 0.96, 1.02], &[3.4, 2.2, 1.6], true);
        assert!(super::is_template_tune(&parse_mclr(&tpl_inertia)));

        // Non-zero size and inertia, but every forward gear is still 4.0: rejected.
        let tpl_gears = build_synth_r50([1.9, 1.37, 4.65], [1.0, 2.0, 3.0], [0.95, 1.0, 0.96, 1.02], &[4.0; 20], true);
        assert!(super::is_template_tune(&parse_mclr(&tpl_gears)));

        // Missing vehGyro: fails SimTunes::parse, rejected.
        let no_gyro = build_synth_r50([1.9, 1.37, 4.65], [1.0, 2.0, 3.0], [0.95, 1.0, 0.96, 1.02], &[3.4, 2.2, 1.6], false);
        assert!(super::is_template_tune(&parse_mclr(&no_gyro)));

        // Valid custom GT-R tune: accepted.
        let custom = build_synth_r50([1.9, 1.37, 4.65], [1.0, 2.0, 3.0], [0.95, 1.0, 0.96, 1.02], &[3.4, 2.2, 1.6, 1.2, 0.98, 0.79], true);
        assert!(!super::is_template_tune(&parse_mclr(&custom)));

        // Valid custom tune with zero FenderEdge (allowed; load_car logs a warning).
        let custom_no_fender = build_synth_r50([1.9, 1.37, 4.65], [1.0, 2.0, 3.0], [0.0; 4], &[3.4, 2.2, 1.6], true);
        assert!(!super::is_template_tune(&parse_mclr(&custom_no_fender)));
    }

    #[test]
    fn cut_gtr_tune_resolution_prefers_custom_and_falls_back_to_r8() {
        let root = std::env::temp_dir().join(format!("mcla_gtr_tune_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let gtr_dir = root.join(crate::catalog::CUT_GTR);
        let r8_dir = root.join("vp_aud_r8_08");
        let mod_dir = root.join("mod_overlay");
        std::fs::create_dir_all(&gtr_dir).unwrap();
        std::fs::create_dir_all(&r8_dir).unwrap();
        std::fs::create_dir_all(&mod_dir).unwrap();

        let template = build_synth_r50([0.0; 3], [0.0; 3], [0.0; 4], &[4.0; 6], true);
        let custom = build_synth_r50([1.9, 1.37, 4.65], [1.0, 2.0, 3.0], [0.95, 1.0, 0.96, 1.02], &[3.4, 2.2, 1.6, 1.2, 0.98, 0.79], true);
        let r8_file = r8_dir.join("r8.r50");
        let gtr_tpl = gtr_dir.join("disc_template.r50");
        let gtr_custom = gtr_dir.join("data_custom.r50");
        let mod_custom = mod_dir.join("mod_custom.r50");
        let mod_tpl = mod_dir.join("mod_template.r50");

        std::fs::write(&r8_file, &custom).unwrap();
        std::fs::write(&gtr_tpl, &template).unwrap();
        std::fs::write(&gtr_custom, &custom).unwrap();
        std::fs::write(&mod_custom, &custom).unwrap();
        std::fs::write(&mod_tpl, &template).unwrap();

        // 1. No GT-R tune anywhere -> falls back to R8.
        let picked = super::resolve_tune_r50_with_overlay(&gtr_dir, crate::catalog::CUT_GTR, vec![], &[], false);
        assert_eq!(picked, vec![r8_file.clone()]);

        // 2. Disc template only -> falls back to R8.
        let picked = super::resolve_tune_r50_with_overlay(&gtr_dir, crate::catalog::CUT_GTR, vec![gtr_tpl.clone()], &[], false);
        assert_eq!(picked, vec![r8_file.clone()]);

        // 3. Valid custom tune in data folder -> uses own data tune (even alongside template).
        let picked = super::resolve_tune_r50_with_overlay(&gtr_dir, crate::catalog::CUT_GTR, vec![gtr_tpl.clone(), gtr_custom.clone()], &[], false);
        assert_eq!(picked, vec![gtr_custom.clone()]);

        // 4. Valid custom tune in mod overlay -> wins over data folder template and R8.
        let picked = super::resolve_tune_r50_with_overlay(&gtr_dir, crate::catalog::CUT_GTR, vec![gtr_tpl.clone()], &[mod_custom.clone()], false);
        assert_eq!(picked, vec![mod_custom.clone()]);

        // 5. Template in mod overlay + valid custom in data folder -> skips template, uses data custom.
        let picked = super::resolve_tune_r50_with_overlay(&gtr_dir, crate::catalog::CUT_GTR, vec![gtr_custom.clone()], &[mod_tpl.clone()], false);
        assert_eq!(picked, vec![gtr_custom.clone()]);

        // 6. Template in both mod overlay and data folder -> falls back to R8.
        let picked = super::resolve_tune_r50_with_overlay(&gtr_dir, crate::catalog::CUT_GTR, vec![gtr_tpl], &[mod_tpl], false);
        assert_eq!(picked, vec![r8_file]);

        // 7. Garage camera donor helper remains intact for unfinished `.garage` merging.
        assert_eq!(crate::catalog::tune_donor(crate::catalog::CUT_GTR), Some("vp_aud_r8_08"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Confirms across all extracted `vp*` vehicles that only the cut GT-R is classified as a
    /// template `.r50` (all 60 real cars and 4 bikes pass).
    #[test]
    #[ignore = "requires MCLA_DATA_DIR with the user's extracted disc"]
    fn disc_vp_tunes_only_gtr_is_template() {
        let dir = std::env::var("MCLA_DATA_DIR").expect("MCLA_DATA_DIR");
        let root = std::path::Path::new(&dir).join("resources/vehicle");
        let mut templates = Vec::new();
        let mut checked = 0usize;
        for e in std::fs::read_dir(&root).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("vp") {
                continue;
            }
            for p in super::r50_files(&e.path()) {
                let res = super::load_resource_file(&p).unwrap();
                checked += 1;
                if super::is_template_tune(&res) {
                    templates.push(name.clone());
                }
            }
        }
        assert!(checked >= 65, "checked only {checked} vp* r50 files");
        assert_eq!(templates, vec![crate::catalog::CUT_GTR]);
    }
}
