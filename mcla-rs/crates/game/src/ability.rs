//! Special abilities: Zone (slow motion), Agro (plough through traffic), Roar (clear
//! the road ahead) and EMP (kill the engines around you). A meter fills through
//! skilful driving - speed, drifting, air time, slipstreaming, near misses - and one
//! full meter buys one use.

use crate::vehicles::Vehicles;
use glam::Vec3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Zone,
    Agro,
    Roar,
    Emp,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Zone, Kind::Agro, Kind::Roar, Kind::Emp];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Zone => "ZONE",
            Kind::Agro => "AGRO",
            Kind::Roar => "ROAR",
            Kind::Emp => "EMP",
        }
    }
    /// How long the effect lasts once triggered (s).
    fn duration(self) -> f32 {
        match self {
            Kind::Zone => 5.0,
            Kind::Agro => 8.0,
            Kind::Roar => 1.2,
            Kind::Emp => 0.8,
        }
    }
    /// The career's name of the ability (the "Pulse" system is the EMP) and its use counter.
    pub fn system(self) -> (&'static str, &'static str) {
        match self {
            Kind::Zone => ("Zone", "gZON"),
            Kind::Agro => ("Agro", "gAGR"),
            Kind::Roar => ("Roar", "gROR"),
            Kind::Emp => ("Pulse", "gPUL"),
        }
    }
}

/// What the disc says of one ability (`tune/vehicle/<zone|agro|roar|pulse>.specialability`).
#[derive(Clone, Copy, Debug)]
pub struct AbilityTune {
    /// gauge per second lost while the ability runs (in game time)
    pub drain: f32,
    /// seconds for the camera / time warp to come in and to go out
    pub in_time: f32,
    pub out_time: f32,
    /// degrees added to the lens and scale of the camera's distance while it runs
    pub fov_offset: f32,
    pub dist_scale: f32,
    /// world time scale while it runs (Zone)
    pub time_warp: f32,
    /// the gauge: per second gained above ThresholdSpeed (times 1 + ThresholdSpeedFactor per
    /// 100 m/s over it), per second lost below it, and lost for a moment (the timer) after
    /// hitting a car, a prop or the city; the least gauge the ability can be fired with
    pub increase: f32,
    pub decrease: f32,
    pub threshold_speed: f32,
    pub threshold_factor: f32,
    pub strike: [f32; 3],
    pub strike_timer: f32,
    pub min_gauge: f32,
    /// how far the blast reaches: ExplosionVelocity x ExplosionDuration (m)
    pub reach: f32,
    /// the Agro strike's fields (F-70024; only the agro file's are used)
    pub agro: crate::physics::agro::Tune,
}

impl AbilityTune {
    /// The static constructors' values (F-32980 and its four twins; the same for every ability, tools/pu_ability_tune_reference.py):
    /// what a tune file that leaves a key out gets. The file's keys replace them in `parse`.
    fn fallback(_kind: Kind) -> AbilityTune {
        AbilityTune {
            drain: 0.2,
            in_time: 1.0,
            out_time: 1.0,
            fov_offset: 0.0,
            dist_scale: 1.0,
            time_warp: 0.239,
            increase: 0.025,
            decrease: 0.3,
            threshold_speed: 13.41,
            threshold_factor: 5.0,
            strike: [0.5, 0.25, 0.05],
            strike_timer: 0.25,
            min_gauge: 0.1,
            reach: 100.0,
            agro: crate::physics::agro::Tune::CONSTRUCTED,
        }
    }

    fn load(data_dir: &str, kind: Kind) -> AbilityTune {
        let name = match kind {
            Kind::Zone => "zone",
            Kind::Agro => "agro",
            Kind::Roar => "roar",
            Kind::Emp => "pulse",
        };
        let h = mcla_formats::hash::joaat(&format!("{name}.specialability"));
        let Ok(text) = std::fs::read_to_string(std::path::Path::new(data_dir).join("tune/vehicle").join(format!("0x{h:08x}"))) else { return AbilityTune::fallback(kind) };
        AbilityTune::parse(kind, &text)
    }

    /// The tune file's text over the constructor's values (ExplosionVelocity 100 and ExplosionDuration 1 when a file leaves them out).
    fn parse(kind: Kind, text: &str) -> AbilityTune {
        let mut t = AbilityTune::fallback(kind);
        let (mut ev, mut ed) = (100.0f32, 1.0f32);
        for l in text.lines() {
            let mut it = l.split_whitespace();
            let (Some(k), Some(v)) = (it.next(), it.next().and_then(|x| x.parse::<f32>().ok())) else { continue };
            match k {
                "SpecialAbilityDecreaseRateWhenActive" if v < 0.0 => t.drain = -v,
                "InTime" if v > 0.0 => t.in_time = v,
                "OutTime" if v > 0.0 => t.out_time = v,
                "FovOffset" => t.fov_offset = v,
                "DistScale" if v > 0.0 => t.dist_scale = v,
                "m_rSlowMotionTimeWarp" if v > 0.0 => t.time_warp = v,
                "SpecialAbilityIncreaseRate" if v > 0.0 => t.increase = v,
                "SpecialAbilityDecreaseRate" if v < 0.0 => t.decrease = -v,
                "ThresholdSpeed" if v > 0.0 => t.threshold_speed = v,
                "ThresholdSpeedFactor" => t.threshold_factor = v,
                "VehicleStrikeDecreaseRate" if v < 0.0 => t.strike[0] = -v,
                "PropStrikeDecreaseRate" if v < 0.0 => t.strike[1] = -v,
                "CityStrikeDecreaseRate" if v < 0.0 => t.strike[2] = -v,
                "m_rSpecialAbilityDecreaseTimer" if v > 0.0 => t.strike_timer = v,
                "MinGaugeThreshold" => t.min_gauge = v.max(0.0),
                "ExplosionVelocity" => ev = v,
                "ExplosionDuration" => ed = v,
                _ => {}
            }
        }
        if ev * ed > 1.0 && matches!(kind, Kind::Roar | Kind::Emp) {
            t.reach = ev * ed;
        }
        t.agro = crate::physics::agro::Tune::read(text, t.agro);
        t
    }
}

pub struct Abilities {
    pub kind: Kind,
    /// the four abilities' tuning, in the order of `Kind::ALL`
    pub tunes: [AbilityTune; 4],
    /// seconds since the running ability was triggered
    since: f32,
    running: bool,
    /// after a collision: seconds left of losing gauge, and at what rate
    strike_left: f32,
    strike_rate: f32,
    last_impact: f32,
    /// the screen tints of Zone and Agro (inner, outer RGBA; `screenTint`)
    pub tints: [[[f32; 4]; 2]; 2],
    /// 0..1, full = ready
    pub meter: f32,
    /// seconds of the running effect left
    pub active: f32,
    near_miss_cool: f32,
    /// level of each ability (0..2; they grow with use), in the order of `Kind::ALL`
    pub levels: [u8; 4],
    /// the cameras' ramp (ab +44, F-75610): up at 1 / InTime a second while it runs, down at 1 / OutTime
    cam_b: f32,
    /// the clock the strike cooldown reads (F-41549: the unpaused seconds)
    clock: f32,
    /// what Agro's strikes left for the game: camera jolts (ShakeTime, amplitude) and the strikes counted (stat gAGH)
    agro_jolts: Vec<(f32, f32)>,
    agro_strikes: u32,
    /// the Agro crash sounds of the strikes since the last update: the struck ambient car's uid, the contact point
    agro_crashes: Vec<(u32, glam::Vec3)>,
}

impl Abilities {
    pub fn new() -> Abilities {
        Abilities {
            kind: Kind::Zone,
            tunes: Kind::ALL.map(AbilityTune::fallback),
            since: 0.0,
            running: false,
            strike_left: 0.0,
            strike_rate: 0.0,
            last_impact: 0.0,
            tints: [[[0.0, 0.333, 0.8, 0.0], [0.204, 0.294, 0.659, 0.118]], [[0.012, 0.0, 0.0, 0.49], [0.051, 0.0, 0.0, 1.0]]],
            meter: 0.0,
            cam_b: 0.0,
            clock: 0.0,
            agro_jolts: Vec::new(),
            agro_strikes: 0,
            agro_crashes: Vec::new(),
            active: 0.0,
            near_miss_cool: 0.0,
            levels: [0; 4],
        }
    }

    /// Read the abilities' tuning from the disc.
    pub fn load(&mut self, data_dir: &str) {
        self.tunes = Kind::ALL.map(|k| AbilityTune::load(data_dir, k));
        // the tint file's name is not known: it is the one screenTint in the folder
        if let Ok(rd) = std::fs::read_dir(std::path::Path::new(data_dir).join("tune/vehicle")) {
            for e in rd.flatten() {
                let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
                if !text.contains("screenTint") {
                    continue;
                }
                for l in text.lines() {
                    let mut it = l.split_whitespace();
                    let Some(k) = it.next() else { continue };
                    let v: Vec<f32> = it.filter_map(|x| x.parse().ok()).collect();
                    if v.len() == 4 {
                        let c = [v[0], v[1], v[2], v[3]];
                        match k {
                            "m_vZoneColorA" => self.tints[0][0] = c,
                            "m_vZoneColorB" => self.tints[0][1] = c,
                            "m_vAgroColorA" => self.tints[1][0] = c,
                            "m_vAgroColorB" => self.tints[1][1] = c,
                            _ => {}
                        }
                    }
                }
            }
        }
        log::info!("abilities: {:?}", self.tunes.map(|t| (t.drain, t.fov_offset, t.dist_scale, t.time_warp)));
    }

    fn tune(&self) -> &AbilityTune {
        &self.tunes[Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0)]
    }

    /// How far in the running ability's look is (0..1): in over InTime, out over OutTime.
    pub fn blend(&self) -> f32 {
        if self.active <= 0.0 {
            return 0.0;
        }
        let t = self.tune();
        (self.since / t.in_time.max(0.05)).min(1.0).min((self.active / t.out_time.max(0.05)).min(1.0))
    }

    /// The cameras' ramp, once a frame on real time (F-75610).
    pub fn cam_step(&mut self, dt: f32) {
        let t = self.tune();
        let (i, o) = (t.in_time, t.out_time);
        self.cam_b = if self.running { (self.cam_b + dt / i.max(1e-4)).min(1.0) } else { (self.cam_b - dt / o.max(1e-4)).max(0.0) };
    }

    /// What the ability does to the bumper and cockpit lens (F-75610: ab +36 / +40): FovOffset
    /// and 1 + (DistScale - 1) by k = (1 - cos(pi b)) / 2 of the ramp.
    pub fn camera(&self) -> (f32, f32) {
        let t = self.tune();
        let k = (1.0 - (std::f32::consts::PI * self.cam_b).cos()) * 0.5;
        (t.fov_offset * k, 1.0 + (t.dist_scale - 1.0) * k)
    }

    /// The ability runs (ab +48 == 3): the chase views go to the ability camera.
    pub fn running(&self) -> bool {
        self.running
    }

    /// InTime / OutTime of the ability in use: the ability camera's blends in and out.
    pub fn cam_times(&self) -> (f32, f32) {
        let t = self.tune();
        (t.in_time, t.out_time)
    }

    /// Screen tint of the running ability (inner, outer RGBA), if it has one.
    pub fn tint(&self) -> Option<[[f32; 4]; 2]> {
        if self.active <= 0.0 {
            return None;
        }
        match self.kind {
            Kind::Zone => Some(self.tints[0]),
            Kind::Agro => Some(self.tints[1]),
            _ => None,
        }
    }

    pub fn cycle(&mut self) {
        if self.active > 0.0 {
            return;
        }
        let i = Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0);
        self.kind = Kind::ALL[(i + 1) % Kind::ALL.len()];
    }

    /// Length of the current ability's effect: a level adds three tenths.
    fn duration(&self) -> f32 {
        let i = Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0);
        // a full gauge drains at the file's rate - in game time, so Zone's slow motion
        // stretches it; the blasts (Roar, the pulse) are over in a moment on screen
        let t = &self.tunes[i];
        let full = match self.kind {
            Kind::Zone => 1.0 / t.drain.max(0.05) / t.time_warp.clamp(0.05, 1.0),
            Kind::Agro => 1.0 / t.drain.max(0.05),
            _ => self.kind.duration(),
        };
        full * (1.0 + 0.3 * self.levels[i] as f32)
    }

    /// Firing requires a full charge (F-23098 -> F-51123 check the banked charge count, earned
    /// when the gauge reaches 1.0 in F-75610; MinGaugeThreshold is not read on activation).
    pub fn ready(&self) -> bool {
        !self.running && self.meter >= 1.0
    }

    /// World time scale: Zone slows everything down.
    pub fn time_scale(&self) -> f32 {
        if self.kind == Kind::Zone && self.active > 0.0 {
            // (m_rSlowMotionTimeWarp, eased in and out over InTime / OutTime)
            1.0 + (self.tune().time_warp - 1.0) * self.blend()
        } else {
            1.0
        }
    }

    /// Step 19e, the Agro power-up (F-68975): the car's ability is made `kind`
    /// (F-36012), its gauge full and running (F-77604). Returns the one it was.
    pub fn powerup_run(&mut self, kind: Kind) -> Kind {
        let prev = self.kind;
        self.kind = kind;
        self.meter = 1.0;
        self.running = true;
        self.since = 0.0;
        prev
    }

    /// Its end (F-50212): stopped (F-71290) and the car's own ability back.
    pub fn powerup_stop(&mut self, prev: Kind) {
        self.running = false;
        self.active = 0.0;
        self.kind = prev;
    }

    pub fn agro(&self) -> bool {
        self.kind == Kind::Agro && self.active > 0.0
    }

    /// 0..1 strength of the on-screen effect.
    pub fn fx(&self) -> f32 {
        if self.active <= 0.0 {
            0.0
        } else {
            (self.active / self.duration()).clamp(0.0, 1.0).sqrt()
        }
    }

    /// What Agro's strikes of the frames since the last call asked of the game: the camera jolts
    /// (ShakeTime, ShakeScale; the user's camera, F-70024) and how many strikes to count in gAGH.
    /// The Agro crash sounds the strikes of the last update asked for (the sound pass plays them, `collaudio::agro_crash`).
    pub fn agro_crashes(&self) -> &[(u32, glam::Vec3)] {
        &self.agro_crashes
    }

    pub fn take_agro(&mut self) -> (Vec<(f32, f32)>, u32) {
        (std::mem::take(&mut self.agro_jolts), std::mem::take(&mut self.agro_strikes))
    }

    /// Advance: fill the meter from the player's driving, trigger on `fire`, and apply
    /// the instant effects to the cars around. `dt` is real time.
    /// `prop_hit`: a prop was knocked this frame - only for a player car that has no hook (no
    /// original body: no per-contact classes), where the old trigger stays (approx.).
    /// `crashed`: the player's crash flags (chassis +592) are set: no gauge strike is armed.
    pub fn update(&mut self, vehicles: &mut Vehicles, fire: bool, prop_hit: bool, crashed: bool, dt: f32) -> Option<Kind> {
        self.since += dt;
        self.clock += dt;
        self.near_miss_cool = (self.near_miss_cool - dt).max(0.0);
        // ---- the contact hook's side (F-46500, physics/agro.rs): the player's car is told what runs; the
        // strikes its contacts left since the last frame come back ----
        let agro_run = self.running && self.kind == Kind::Agro;
        let agro_tune = self.tunes[Kind::ALL.iter().position(|k| *k == Kind::Agro).unwrap_or(1)].agro;
        let mut armed = None;
        self.agro_crashes.clear();
        for c in vehicles.cars.iter_mut() {
            let Some(vs) = c.state.veh.as_deref_mut() else { continue };
            let h = &mut vs.agro;
            h.armed = c.is_player;
            if c.is_player {
                (h.agro_run, h.running, h.crashed, h.tune, h.now) = (agro_run, self.running, crashed, Some(agro_tune), self.clock);
                self.agro_jolts.append(&mut h.out.jolts);
                self.agro_strikes += std::mem::take(&mut h.out.strikes);
                self.agro_crashes.append(&mut h.out.crashes);
                armed = Some(h.out.gauge.take());
            }
        }
        let Some(pi) = vehicles.cars.iter().position(|c| c.is_player) else { return None };
        let (ppos, pvel, pfwd, impact) = {
            let c = &vehicles.cars[pi];
            (c.state.pos, c.state.vel, c.state.forward(), c.state.last_impact)
        };
        let speed = pvel.length();

        let near_miss = false;
        let dtg = dt * self.time_scale();
        // ---- the gauge (specialAbility, F-65241): it only grows with speed - above
        // ThresholdSpeed, faster the further above; below it, and for a moment after every
        // collision, it runs down; while the ability runs it drains at its own rate, in game
        // time, and the ability ends when it is empty ----
        let _ = near_miss;
        let tune = *self.tune();
        let level = self.levels[Kind::ALL.iter().position(|k| *k == self.kind).unwrap_or(0)] as f32;
        let warp = if self.kind == Kind::Zone { tune.time_warp.clamp(0.05, 1.0) } else { 1.0 };
        // (a contact of the car re-arms its strike: vehicle / prop / the city's wall; a car without a hook keeps the
        // old trigger - the car's impact or a prop knocked - and cannot tell a car from the city: approx.)
        let hit = match armed {
            Some(g) => g,
            None => (impact > self.last_impact + 0.05 || prop_hit).then_some(if prop_hit { 1 } else { 2 }),
        };
        self.last_impact = impact;
        if self.running {
            let drain = tune.drain.max(0.02) / (1.0 + 0.3 * level);
            self.meter -= drain * dtg;
            if self.meter <= 0.0 {
                self.meter = 0.0;
                self.running = false;
                self.active = 0.0;
            } else {
                // (what is left on the clock)
                self.active = self.meter / drain / warp;
            }
        } else {
            self.active = 0.0;
            if let Some(g) = hit {
                // a car, a prop, or the city itself
                self.strike_rate = tune.strike[g];
                self.strike_left = tune.strike_timer;
            }
            if self.strike_left > 0.0 {
                self.strike_left -= dtg;
                self.meter -= self.strike_rate * dtg;
            } else if speed > tune.threshold_speed {
                self.meter += ((speed - tune.threshold_speed).clamp(0.0, 100.0) * tune.threshold_factor * 0.01 + 1.0) * tune.increase * dtg;
            } else {
                self.meter -= tune.decrease * dtg;
            }
            self.meter = self.meter.clamp(0.0, 1.0);
        }

        // ---- trigger ----
        let mut fired = None;
        if fire && self.ready() {
            self.running = true;
            self.since = 0.0;
            self.active = self.meter / (tune.drain.max(0.02) / (1.0 + 0.3 * level)) / warp;
            fired = Some(self.kind);
            match self.kind {
                Kind::Roar => {
                    // traffic ahead dives out of the way
                    for (i, c) in vehicles.cars.iter_mut().enumerate() {
                        if i == pi || c.parked.is_some() {
                            continue;
                        }
                        let rel = c.state.pos - ppos;
                        let ahead = rel.dot(pfwd);
                        let lat = rel - pfwd * ahead;
                        if ahead > -5.0 && ahead < tune.reach && lat.length() < 14.0 {
                            let side = Vec3::new(-pfwd.z, 0.0, pfwd.x);
                            let dir = if lat.dot(side) >= 0.0 { side } else { -side };
                            let k = 1.0 - (ahead.max(0.0) / tune.reach.max(1.0)) * 0.6;
                            c.state.vel += dir * 9.0 * k + Vec3::Y * 1.5 * k;
                            c.state.ang_vel.y += if lat.dot(side) >= 0.0 { 1.2 } else { -1.2 } * k;
                            c.stunned = c.stunned.max(2.5);
                        }
                    }
                }
                Kind::Emp => {
                    // every engine around dies for a few seconds
                    for (i, c) in vehicles.cars.iter_mut().enumerate() {
                        if i == pi || c.parked.is_some() {
                            continue;
                        }
                        if c.state.pos.distance(ppos) < tune.reach {
                            c.stunned = c.stunned.max(4.5);
                        }
                    }
                }
                Kind::Zone | Kind::Agro => {}
            }
        }
        fired
    }
}

#[cfg(test)]
mod original_tune_tests {
    use super::*;

    /// The five static constructors (F-32980 and its twins) run offline: the 52 words of each tune object. A tune file that leaves
    /// a key out gets these; an empty file's `parse` must equal them field by field.
    #[test]
    fn constructor_defaults_match_the_original() {
        let text = include_str!("testdata/pu_ability_tune_ref.txt");
        let mut n = 0;
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let _name = it.next().unwrap();
            let w: Vec<u32> = it.map(|x| u32::from_str_radix(&x.replace('_', ""), 16).unwrap()).collect();
            assert_eq!(w.len(), 52);
            let f = |off: usize| f32::from_bits(w[off / 4]);
            for kind in Kind::ALL {
                let t = AbilityTune::parse(kind, "");
                assert_eq!(t.increase, f(16));
                assert_eq!(t.decrease, -f(20));
                assert_eq!(t.strike_timer, f(24));
                assert_eq!(t.strike[1], -f(28));
                assert_eq!(t.strike[0], -f(32));
                assert_eq!(t.strike[2], -f(36));
                assert_eq!(t.drain, -f(40));
                assert_eq!(t.threshold_speed, f(48));
                assert_eq!(t.threshold_factor, f(52));
                assert_eq!(t.min_gauge, f(148));
                assert_eq!(t.reach, f(152) * f(156));
                assert_eq!(t.fov_offset, f(164));
                assert_eq!(t.dist_scale, f(168));
                assert_eq!(t.in_time, f(172));
                assert_eq!(t.out_time, f(176));
                // the nested warp object at +180: m_rSlowMotionTimeWarp at its +16
                assert_eq!(t.time_warp, f(196));
                let a = &t.agro;
                assert_eq!((a.force.x, a.force.y, a.force.z), (f(64), f(68), f(72)));
                assert_eq!((a.strike_torque.x, a.strike_torque.y, a.strike_torque.z), (f(80), f(84), f(88)));
                assert_eq!((a.variant.x, a.variant.y, a.variant.z), (f(96), f(100), f(104)));
                assert_eq!((a.shake_time, a.shake_scale, a.player_accel, a.speed_force_scale), (f(112), f(116), f(120), f(124)));
                assert_eq!((a.threshold_speed, a.delay), (f(48), f(128)));
                let flags = w[33].to_be_bytes();
                assert_eq!((a.scale_by_speed, a.random_side, a.feedback), (flags[0] != 0, flags[1] != 0, flags[2] != 0));
                assert_eq!(flags[3], 0);
            }
            n += 1;
        }
        assert_eq!(n, 5);
    }

    /// A file's keys replace the defaults; a key it leaves out keeps the constructor's value.
    #[test]
    fn a_files_keys_replace_the_defaults() {
        let t = AbilityTune::parse(Kind::Roar, "SpecialAbilityDecreaseRateWhenActive -0.5\nInTime 2\nExplosionVelocity 200\nExplosionDuration 0.9\nForce 1 2 3\n");
        assert_eq!((t.drain, t.in_time, t.out_time, t.increase), (0.5, 2.0, 1.0, 0.025));
        assert_eq!(t.reach, 200.0f32 * 0.9);
        assert_eq!(t.agro.force, Vec3::new(1.0, 2.0, 3.0));
    }

    /// Activation requires a full charge (1.0) regardless of MinGaugeThreshold (F-23098, F-51123, F-75610).
    #[test]
    fn ready_requires_full_meter() {
        let mut ab = Abilities::new();
        for (i, kind) in Kind::ALL.iter().enumerate() {
            ab.kind = *kind;
            ab.tunes[i].min_gauge = if matches!(kind, Kind::Zone | Kind::Agro) { 0.0 } else { 0.1 };
            ab.running = false;
            for meter in [0.0, 0.03, 0.15, 0.5, 0.99] {
                ab.meter = meter;
                assert!(!ab.ready(), "{kind:?} should not be ready at meter {meter}");
            }
            ab.meter = 1.0;
            assert!(ab.ready(), "{kind:?} should be ready at full meter");
            ab.running = true;
            assert!(!ab.ready(), "{kind:?} should not be ready while running");
        }
    }
}
