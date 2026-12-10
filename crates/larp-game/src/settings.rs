//! The title's graphics settings the layer offers the player (the
//! settings file and the menu over the game, `larp_hle::settings`):
//! where each lies in the title's settings block, its type, the values
//! offered, and when a change reaches the picture.
//!
//! The block (0x6F8 bytes) is the one `frame_settings_mgr_apply` takes
//! and makes current: a profile part at +0x10 and the system part at
//! +0x450, whose graphics part is at +0x460, its advanced graphics part
//! at +0x4E0 and its video part at +0x628. Offsets here are of the
//! block, as read in the title's code.

/// The size of a settings block.
pub const BLOCK_SIZE: usize = 0x6F8;

/// How a field is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One byte, 0 or 1.
    Bool,
    U32,
    I32,
    F32,
}

/// What an option sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A field of the title's settings block, at this offset.
    Field { at: usize, kind: Kind },
    /// The render size while an upscaler of ours answers the title's, as
    /// a part of the output size (`apps/larp` `fsr_render_size`).
    UpscalerScale,
    /// The driver's low latency mode (`larp_gpu::reflex`): 0 off, 1 on,
    /// 2 on with boost.
    Reflex,
    /// What answers the title's upscaler (`larp_gpu::dlss`): 0 the
    /// title's own, 1 DLSS, 2 FSR.
    Upscaler,
    /// The upscaled picture's sharpening (`larp_gpu::sharpen`): 0 off
    /// to 1.
    Sharpening,
    /// Live exposure brightness offset in EV (`larp_gpu::planes`): -2.0 to +2.0.
    Exposure,
    HudPlacement,
    HudScale,
    /// The pictures frame generation makes to each of the title's frames
    /// (`larp_gpu::dlssfg`): 0 none, 1 to 5.
    FrameGeneration,
    /// What generates them (`larp_gpu::dlssfg`): 1 DLSS, 2 FSR.
    FrameGenerator,
    /// The levels below the title's choice every streamed texture is asked
    /// for (`larp_gpu::cardmem` `ask_texture_drop`): 0 to 2.
    TextureDetail,
    /// Opt-in NVAPI CPU-Visible VRAM (CVV) for NVIDIA GPUs with Resizable BAR /
    /// expanded BAR1 (> 256 MiB) when D3D12 `GPU_UPLOAD` is unavailable: 0 off, 1 on.
    NvapiCvv,
    /// The title's first-person view (`larp_hle::firstperson`): 0 off,
    /// 1 on.
    FirstPerson,
    /// Display language for the layer's menu, overlay and advisor
    /// (`larp_core::i18n`): index into `LANGUAGE_TAGS`, or `None` for auto.
    Language,
    /// A size, two u32 fields of the title's settings block: the width at
    /// `width_at`, the height at `height_at`. Its choices' values are
    /// [`size`]'s.
    OutputSize { width_at: usize, height_at: usize },
}

impl Target {
    /// The text of what the layer does with one of its own options left
    /// at default; `None` for a field of the title's, whose default is the
    /// title's value.
    pub const fn layer_default(self) -> Option<&'static str> {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => None,
            Target::Upscaler => Some("DLSS where the card has it, else FSR"),
            Target::UpscalerScale => Some("performance"),
            Target::Sharpening => Some("off"),
            Target::Exposure => Some("0.0 EV"),
            Target::HudPlacement => Some("centered"),
            Target::HudScale => Some("100%"),
            Target::Reflex => Some("on"),
            Target::FrameGeneration => Some("off"),
            Target::FrameGenerator => Some("DLSS where the card has it, else FSR"),
            Target::TextureDetail => Some("full"),
            Target::NvapiCvv => Some("off"),
            Target::Language => Some("auto"),
            Target::FirstPerson => Some("off"),
        }
    }

    /// Whether it sets fields of the title's settings block (else it is one
    /// of the layer's own options).
    pub const fn in_block(self) -> bool {
        match self {
            Target::Field { .. } | Target::OutputSize { .. } => true,
            Target::UpscalerScale
            | Target::Reflex
            | Target::Upscaler
            | Target::Sharpening
            | Target::HudPlacement
            | Target::HudScale
            | Target::Exposure
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::TextureDetail
            | Target::NvapiCvv
            | Target::FirstPerson
            | Target::Language => false,
        }
    }
}

/// A size as one number, a [`Choice`]'s value for [`Target::OutputSize`]:
/// width x 65536 + height. Both sides are below 65536, so the number is
/// below 2^32 and an f64 holds it exactly; [`size_of`] gives the two back.
pub const fn size(width: u32, height: u32) -> f64 {
    (width as u64 * 65536 + height as u64) as f64
}

/// The width and the height of a number made by [`size`].
pub fn size_of(v: f64) -> (u32, u32) {
    let n = v as u64;
    ((n >> 16) as u32, (n & 0xFFFF) as u32)
}

/// When a changed value reaches the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// While it runs: the title does not list the field among those
    /// whose change needs a restart (`frame_settings_needs_restart_cmp`),
    /// and the change goes the way the title's own changes go (its
    /// settings manager's set, then its commit at the manager's update).
    Now,
    /// While it runs, by the title's frame reset: the title lists the
    /// field among those whose change it keeps apart
    /// (`frame_settings_needs_restart_cmp`). Its settings manager's set
    /// puts such a change into its restart-pending block and asks for a
    /// frame reset; at the next frame boundary the render thread commits
    /// the block, gives the alias pool back, runs the 48 callbacks that
    /// make the targets, pools and passes again from the current
    /// settings, and builds the pool anew (the frame reset).
    /// The change goes to the same set as one that takes
    /// effect at once.
    Reset,
    /// At the next start, for the reason given: the field's only reader
    /// runs once.
    Start(&'static str),
}

/// The page of the menu and the section of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Fields whose effect was read in the title's code, and the layer's
    /// own option.
    Picture,
    /// Fields the title reads whose effect on this host is not known.
    Untested,
}

/// One value offered: its text in the file and the menu, and the number
/// stored (as the field's kind; for one of the layer's own options, as its
/// [`Target`] says).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    pub text: &'static str,
    pub value: f64,
}

/// One option of the file and the menu.
#[derive(Debug, Clone, Copy)]
pub struct Setting {
    /// The file's key (ours, not the title's).
    pub key: &'static str,
    pub page: Page,
    pub label: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
    pub target: Target,
    pub choices: &'static [Choice],
    pub when: When,
    /// An environment variable that sets the same thing and wins over
    /// the file.
    pub env: Option<&'static str>,
}

const fn c(text: &'static str, value: f64) -> Choice {
    Choice { text, value }
}

const SWITCH: &[Choice] = &[c("off", 0.0), c("on", 1.0)];
/// The title's quality levels (its enum table 0x146D70D18 also has
/// Custom 4 and Special 5, which are not offered).
const QUALITY: &[Choice] = &[c("low", 0.0), c("medium", 1.0), c("high", 2.0), c("ultra", 3.0)];

const fn field(at: usize, kind: Kind) -> Target {
    Target::Field { at, kind }
}

const fn untested(
    key: &'static str,
    label: &'static str,
    about: &'static str,
    at: usize,
    kind: Kind,
    choices: &'static [Choice],
    when: When,
) -> Setting {
    Setting { key, page: Page::Untested, label, about, target: field(at, kind), choices, when, env: None }
}

/// Keys of options renamed so that the file's key spells the menu's label
/// (old key, current key). A settings file with an old key still loads: the
/// line is read, and saved again, under the current key.
pub const RENAMED_KEYS: &[(&str, &str)] = &[
    ("lod_scale", "object_detail_distance"),
    ("tex_lod_scale_global", "texture_distance_all"),
    ("tex_lod_scale_mat_high", "texture_distance_high_mat"),
    ("tex_lod_scale_mat_med", "texture_distance_medium_mat"),
    ("tex_lod_scale_mat_low", "texture_distance_low_mat"),
    ("tex_lod_scale_buildings", "texture_distance_buildings"),
    ("tex_lod_scale_objects", "texture_distance_objects"),
    ("tex_lod_scale_hd", "texture_distance_hd_models"),
    ("tex_lod_scale_orphan_hd", "texture_distance_lone_hd"),
    ("tex_lod_scale_lod", "texture_distance_distant"),
    ("tex_lod_scale_slod1", "texture_distance_far_1"),
    ("tex_lod_scale_slod2", "texture_distance_far_2"),
    ("tex_lod_scale_slod3", "texture_distance_far_3"),
    ("tex_lod_scale_slod4", "texture_distance_far_4"),
    ("max_tex_upgrades_per_frame", "texture_upgrades_a_frame"),
    ("decoration_resolution_shift", "decoration_texture_shift"),
    ("manual_mip_bias", "texture_level_bias"),
    ("ped_max_texture_quality", "people_texture_limit"),
    ("ped_prop_max_texture_quality", "people_props_texture_limit"),
    ("vehicle_max_texture_quality", "vehicle_texture_limit"),
    ("weapon_max_texture_quality", "weapon_texture_limit"),
];

/// The current key of a renamed option's old key; none for any other key.
pub fn renamed_key(key: &str) -> Option<&'static str> {
    RENAMED_KEYS.iter().find(|(old, _)| *old == key).map(|&(_, new)| new)
}

/// Every option, in the order of the file and the menu. Left out of the
/// title's graphics, advanced graphics and video parts: what the layer's
/// presentation decides on this host (adapter and output, the other
/// resolutions, refresh rate, the window, triple buffering) and the HDR
/// fields (the layer's swap chain is not an HDR one).
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "language",
        page: Page::Picture,
        label: "Language",
        about: "Display language for the menu, performance overlay and advisor. Takes effect immediately.",
        target: Target::Language,
        choices: &[
            c("en", 0.0),
            c("de", 1.0),
            c("fr", 2.0),
            c("pl", 3.0),
            c("tr", 4.0),
            c("zh-CN", 5.0),
            c("zh-TW", 6.0),
            c("es", 7.0),
            c("pt-BR", 8.0),
            c("ru", 9.0),
            c("it", 10.0),
        ],
        when: When::Now,
        env: Some("LARP_LANGUAGE"),
    },
    Setting {
        key: "resolution",
        page: Page::Picture,
        label: "Resolution",
        about: "Output size the title renders at: its window, its back buffers and the targets sized from the output (the render size is a part of it).",
        // video.resolutionFullscreen: frame_settings_fill_device_cfg copies
        // it into the device config and takes the mode of that size from
        // the title's own fixed list (these five sizes; one not in it
        // becomes a listed one there, while the frame resets take the
        // setting as it is). rdev_init makes the window and the back
        // buffers at the config's size, once; nothing makes the back
        // buffers again for a changed size.
        target: Target::OutputSize { width_at: 0x654, height_at: 0x658 },
        choices: &[
            c("3840x2160", size(3840, 2160)),
            c("5120x1440", size(5120, 1440)),
            c("3440x1440", size(3440, 1440)),
            c("2560x1440", size(2560, 1440)),
            c("1920x1080", size(1920, 1080)),
            c("1664x936", size(1664, 936)),
            c("1280x720", size(1280, 720)),
        ],
        when: When::Start("the title makes its window and back buffers at this size once, at start"),
        env: Some("LARP_RESOLUTION"),
    },
    Setting {
        key: "frame_rate",
        page: Page::Picture,
        label: "Frame-rate cap",
        about: "Frames a second the title aims for: the frame interval it asks for and the least step of its game clock.",
        // video.frameRateLimit: frame_settings_apply_display_q makes the
        // target interval and the game timer's least step from it at
        // every apply.
        target: field(0x660, Kind::U32),
        choices: &[c("30", 30.0), c("40", 40.0), c("60", 60.0)],
        when: When::Now,
        env: Some("LARP_FRAME_RATE"),
    },
    Setting {
        key: "upscaler",
        page: Page::Picture,
        label: "Upscaler",
        about: "What upscales the picture: NVIDIA DLSS, AMD FSR (FSR 4 on the AMD cards that have it, else FSR 3.1), DittoSR (its folder dittosr beside larp.exe, or LARP_DITTOSR_PATH) or DLSS Ray Reconstruction (denoises and upscales from the G-buffer's guides; Super Resolution stands in where they or the camera are missing), in place of the title's own, which renders at two thirds of the output size (off).",
        target: Target::Upscaler,
        choices: &[c("off", 0.0), c("dlss", 1.0), c("fsr", 2.0), c("dittosr", 3.0), c("dlss-rr", 4.0)],
        when: When::Reset,
        env: Some("LARP_UPSCALER"),
    },
    Setting {
        key: "upscaler_mode",
        page: Page::Picture,
        label: "Upscaler mode",
        about: "Render size while DLSS, FSR or DittoSR upscales, each side as a part of the output's: native 1 (anti-aliasing alone), ultra quality 0.77, quality 0.667, balanced 0.58, performance 0.5, ultra performance 0.333, to the nearest multiple of 16 pixels.",
        target: Target::UpscalerScale,
        choices: &[
            c("native", 1.0),
            c("ultra quality", 0.77),
            c("quality", 2.0 / 3.0),
            c("balanced", 0.58),
            c("performance", 0.5),
            c("ultra performance", 1.0 / 3.0),
        ],
        when: When::Reset,
        env: Some("LARP_UPSCALER_SCALE"),
    },
    Setting {
        key: "upscaler_sharpening",
        page: Page::Picture,
        label: "Upscaler sharpening",
        about: "Sharpening of the upscaled picture: FSR's own under FSR, NVIDIA Image Scaling's under DLSS, none with the title's own upscaler. DittoSR sharpens by its own dittosr.ini (sharpness). The title's own sharpening never runs with an upscaler.",
        target: Target::Sharpening,
        choices: &[
            c("off", 0.0),
            c("0.1", 0.1),
            c("0.2", 0.2),
            c("0.3", 0.3),
            c("0.4", 0.4),
            c("0.5", 0.5),
            c("0.6", 0.6),
            c("0.7", 0.7),
            c("0.8", 0.8),
            c("0.9", 0.9),
            c("1", 1.0),
        ],
        when: When::Now,
        env: Some("LARP_SHARPENING"),
    },
    Setting {
        key: "hud_placement",
        page: Page::Picture,
        label: "HUD placement",
        about: "Experimental radar placement on native ultrawide output.",
        target: Target::HudPlacement,
        choices: &[c("centered", 0.0), c("screen edges", 1.0)],
        when: When::Now,
        env: Some("LARP_HUD_PLACEMENT"),
    },
    Setting {
        key: "hud_scale",
        page: Page::Picture,
        label: "HUD scale",
        about: "Experimental radar size, anchored at the bottom left.",
        target: Target::HudScale,
        choices: &[c("50%", 0.5), c("75%", 0.75), c("100%", 1.0), c("125%", 1.25), c("150%", 1.5)],
        when: When::Now,
        env: Some("LARP_HUD_SCALE"),
    },
    Setting {
        key: "exposure",
        page: Page::Picture,
        label: "Exposure (EV)",
        about: "Live brightness offset in EV for the finished picture (-2.0 to +2.0 EV). Works immediately without restarting.",
        target: Target::Exposure,
        choices: &[
            c("-2.0", -2.0),
            c("-1.5", -1.5),
            c("-1.0", -1.0),
            c("-0.75", -0.75),
            c("-0.5", -0.5),
            c("-0.25", -0.25),
            c("0.0", 0.0),
            c("+0.25", 0.25),
            c("+0.5", 0.5),
            c("+0.75", 0.75),
            c("+1.0", 1.0),
            c("+1.5", 1.5),
            c("+2.0", 2.0),
        ],
        when: When::Now,
        env: Some("LARP_EXPOSURE"),
    },
    Setting {
        key: "frame_generation",
        page: Page::Picture,
        label: "Frame generation",
        about: "Pictures generated between the title's frames: one to five to each (2x to 6x; FSR and DittoSR make one). Needs DLSS, FSR or DittoSR upscaling.",
        target: Target::FrameGeneration,
        choices: &[c("off", 0.0), c("2x", 1.0), c("3x", 2.0), c("4x", 3.0), c("5x", 4.0), c("6x", 5.0)],
        when: When::Now,
        env: Some("LARP_FRAME_GENERATION"),
    },
    Setting {
        key: "frame_generator",
        page: Page::Picture,
        label: "Frame generator",
        about: "What generates the pictures between the title's frames: NVIDIA DLSS frame generation, AMD FSR's, MVFG, the layer's own (any card, up to 6x), or DittoSR's (its ini's frame_gen=1). Each works with each upscaler.",
        target: Target::FrameGenerator,
        choices: &[c("dlss", 1.0), c("fsr", 2.0), c("mvfg", 3.0), c("ditto", 4.0)],
        when: When::Now,
        env: Some("LARP_FRAME_GENERATOR"),
    },
    Setting {
        key: "reflex",
        page: Page::Picture,
        label: "NVIDIA Reflex",
        about: "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. Boost also holds the card at its highest clock. NVIDIA cards.",
        target: Target::Reflex,
        choices: &[c("off", 0.0), c("on", 1.0), c("boost", 2.0)],
        when: When::Now,
        env: Some("LARP_REFLEX"),
    },
    Setting {
        key: "texture_detail",
        page: Page::Picture,
        label: "Texture detail",
        about: "Streamed textures one or two levels coarser than the title asks for, at every distance: each level down takes about three quarters off the nearest textures' memory on the card. For a card whose memory fills (the VRAM row of the panel, F9).",
        target: Target::TextureDetail,
        choices: &[c("full", 0.0), c("1 level down", 1.0), c("2 levels down", 2.0)],
        when: When::Now,
        env: Some("LARP_TEXTURE_DETAIL"),
    },
    Setting {
        key: "nvapi_cvv",
        page: Page::Picture,
        label: "NVAPI CPU-Visible VRAM (CVV)",
        about: "Opt-in NVIDIA NVAPI CPU-visible VRAM for NVIDIA GPUs with Resizable BAR / expanded BAR1 (> 256 MiB) when D3D12 GPU_UPLOAD is unavailable (e.g. RTX 20 Turing or Windows 10 / pre-24H2 RTX 30/40/50). Off by default; takes effect on next start.",
        target: Target::NvapiCvv,
        choices: &[c("off", 0.0), c("on", 1.0)],
        when: When::Start("host GPU upload buffers are chosen once at device startup"),
        env: Some("LARP_CVV"),
    },
    Setting {
        key: "first_person",
        page: Page::Picture,
        label: "First-person view",
        about: "The view from the character's eyes, on foot and driving (the title has it, no control of its reaches it). F7 switches it too. Game build 1.0.2.1 only.",
        target: Target::FirstPerson,
        choices: SWITCH,
        when: When::Now,
        env: Some("LARP_FIRST_PERSON"),
    },
    Setting {
        key: "scaling_mode",
        page: Page::Picture,
        label: "Render scale (title's)",
        about: "The title's own render size as a part of the output size; while DLSS or FSR upscales its size is used instead.",
        // advancedGraphics.scalingMode: frame_render_ratio_by_mode_q.
        target: field(0x594, Kind::I32),
        choices: &[
            c("1/1", 0.0),
            c("1/2", 1.0),
            c("2/3", 2.0),
            c("3/4", 3.0),
            c("4/5", 4.0),
            c("5/6", 5.0),
            c("7/8", 6.0),
            c("9/10", 7.0),
            c("11/12", 8.0),
            c("14/15", 9.0),
            c("29/30", 10.0),
        ],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "taa",
        page: Page::Picture,
        label: "Temporal anti-aliasing",
        about: "The title's temporal anti-aliasing: 0 turns it off, above 0 on. Under DLSS, FSR and DittoSR the title already runs its FidelityFX path instead of its own TAA2 pass, so leave it at default (the title's own value).",
        // graphics.taa: frame_settings_apply_sharpen_taa_fsr (> 0, == 1).
        target: field(0x4CC, Kind::I32),
        choices: &[c("0", 0.0), c("1", 1.0), c("2", 2.0)],
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur",
        page: Page::Picture,
        label: "Motion blur",
        about: "The title's motion blur.",
        // advancedGraphics.motionBlur: frame_settings_apply_motion_blur.
        target: field(0x56C, Kind::Bool),
        choices: SWITCH,
        when: When::Reset,
        env: None,
    },
    Setting {
        key: "motion_blur_limit",
        page: Page::Picture,
        label: "Motion blur limit",
        about: "Longest blur, the limit of the motion blur's length (the title's default is 16).",
        // advancedGraphics.motionBlurLimit: read every frame by
        // frame_settings_apply_motion_blur.
        target: field(0x570, Kind::F32),
        choices: &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "motion_blur_scale",
        page: Page::Picture,
        label: "Motion blur scale",
        about: "Strength of the motion blur, a factor on its length (the title's default is 1).",
        target: field(0x574, Kind::F32),
        choices: &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0)],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "gamma",
        page: Page::Picture,
        label: "Gamma",
        about: "The picture's gamma, 2.4 at the title's default of 15 (gamma x 0.0533 + 1.6).",
        // graphics.gamma: frame_render_settings_init_q at the renderer's
        // start, and frame_settings_listener_gamma_q, a listener of the
        // settings manager's, at every apply that changes it.
        target: field(0x490, Kind::U32),
        choices: &[
            c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("5", 5.0), c("6", 6.0), c("7", 7.0),
            c("8", 8.0), c("9", 9.0), c("10", 10.0), c("11", 11.0), c("12", 12.0), c("13", 13.0), c("14", 14.0),
            c("15", 15.0), c("16", 16.0), c("17", 17.0), c("18", 18.0), c("19", 19.0), c("20", 20.0), c("21", 21.0),
            c("22", 22.0), c("23", 23.0), c("24", 24.0), c("25", 25.0), c("26", 26.0), c("27", 27.0), c("28", 28.0),
            c("29", 29.0), c("30", 30.0),
        ],
        when: When::Now,
        env: None,
    },
    Setting {
        key: "sync_interval",
        page: Page::Picture,
        label: "Sync interval",
        about: "Display refreshes a frame; it sets the frame rate only while the frame-rate cap is 0.",
        // video.vSync: frame_settings_target_fps.
        target: field(0x664, Kind::U32),
        choices: &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)],
        when: When::Reset,
        env: None,
    },
    untested("desired_fps", "Desired frame rate", "A frame rate the title keeps beside the cap; no reader of it was found.", 0x49c, Kind::U32, &[c("30", 30.0), c("40", 40.0), c("60", 60.0)], When::Now),
    untested("directional_shadow_quality", "Sun shadow quality", "Quality of the sun's shadows.", 0x4a0, Kind::I32, QUALITY, When::Reset),
    untested("global_illumination_quality", "Global illumination quality", "Quality of the global illumination.", 0x4a8, Kind::I32, QUALITY, When::Reset),
    untested("graphics_quality_preset", "Graphics quality preset", "The title's graphics preset number; no reader of it was found.", 0x4ac, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("lighting_quality", "Lighting quality", "Quality of the lighting.", 0x4b4, Kind::I32, QUALITY, When::Now),
    untested("local_shadow_quality", "Local shadow quality", "Quality of the shadows of local lights.", 0x4b8, Kind::I32, QUALITY, When::Reset),
    untested("mirror_quality", "Mirror quality", "Quality of mirror reflections.", 0x4bc, Kind::I32, QUALITY, When::Reset),
    untested("particle_quality", "Particle quality", "Quality of particles.", 0x4c0, Kind::I32, QUALITY, When::Now),
    untested("reflection_quality", "Reflection quality", "Quality of reflections.", 0x4c4, Kind::I32, QUALITY, When::Reset),
    untested("subsurface_scatter_quality", "Subsurface scattering", "Quality of subsurface scattering (skin and the like).", 0x4c8, Kind::I32, QUALITY, When::Reset),
    untested("tessellation", "Tessellation", "Tessellation level.", 0x4d0, Kind::I32, QUALITY, When::Now),
    untested("texture_quality", "Texture quality", "Texture quality; no reader of it was found.", 0x4d4, Kind::I32, QUALITY, When::Now),
    untested("volumetrics_quality", "Volumetrics quality", "Quality of volumetric effects (fog, light shafts).", 0x4d8, Kind::I32, QUALITY, When::Now),
    untested("water_quality", "Water quality", "Quality of water.", 0x4dc, Kind::I32, QUALITY, When::Now),
    untested("async_compute_enabled", "Asynchronous compute", "Lets the title run work on its asynchronous compute queue.", 0x4f0, Kind::Bool, SWITCH, When::Now),
    untested("alpha_transmission", "Light through thin surfaces", "Quality of light through thin surfaces (leaves, cloth).", 0x4f4, Kind::I32, QUALITY, When::Now),
    untested("bvh_quality", "Ray-tracing structure quality", "Quality of the ray-tracing structures.", 0x4f8, Kind::I32, QUALITY, When::Now),
    untested("damage_models_enabled", "Damage models", "Damage models of vehicles and objects.", 0x4fc, Kind::Bool, SWITCH, When::Now),
    untested("decal_quality", "Decal quality", "Quality of decals.", 0x500, Kind::I32, QUALITY, When::Now),
    untested("decoration_texture_shift", "Decoration texture shift", "Resolution of decoration textures, as a power-of-two shift down.", 0x504, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Reset),
    untested("deepsurface_quality", "Deep surface quality", "Quality of deep surfaces (snow, mud, sand that deforms).", 0x508, Kind::I32, QUALITY, When::Reset),
    untested("directional_screen_space_shadow_quality", "Sun screen-space shadows", "Quality of the sun's screen-space shadows.", 0x50c, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("fur_display_quality", "Fur display quality", "Quality of fur.", 0x514, Kind::I32, QUALITY, When::Now),
    untested("grass_lod", "Grass detail distance", "Distance scale of grass detail.", 0x518, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("hair_gpu_memory_budget", "Hair memory budget", "Memory budget of hair on the card.", 0x51c, Kind::I32, QUALITY, When::Now),
    untested("hair_simulation_quality", "Hair simulation quality", "Quality of the hair simulation.", 0x520, Kind::I32, QUALITY, When::Now),
    untested("object_detail_distance", "Object detail distance", "Distance scale of object detail.", 0x524, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_all", "Texture distance, all", "Texture detail distance scale, all textures.", 0x528, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_high_mat", "Texture distance, high mat.", "Texture detail distance scale, high-detail materials.", 0x52c, Kind::F32, &[c("0.0625", 0.0625), c("0.125", 0.125), c("0.1875", 0.1875), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("texture_distance_medium_mat", "Texture distance, medium mat.", "Texture detail distance scale, medium-detail materials.", 0x530, Kind::F32, &[c("0.125", 0.125), c("0.25", 0.25), c("0.375", 0.375), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("2", 2.0)], When::Now),
    untested("texture_distance_low_mat", "Texture distance, low mat.", "Texture detail distance scale, low-detail materials.", 0x534, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_buildings", "Texture distance, buildings", "Texture detail distance scale, buildings.", 0x538, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_objects", "Texture distance, objects", "Texture detail distance scale, objects.", 0x53c, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_hd_models", "Texture distance, HD models", "Texture detail distance scale, high-detail models.", 0x540, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_lone_hd", "Texture distance, lone HD", "Texture detail distance scale, high-detail models without a parent.", 0x544, Kind::F32, &[c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_distance_distant", "Texture distance, distant", "Texture detail distance scale, distant models.", 0x548, Kind::F32, &[c("0.5", 0.5), c("1", 1.0), c("1.5", 1.5), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("texture_distance_far_1", "Texture distance, far 1", "Texture detail distance scale, far models, level 1.", 0x54c, Kind::F32, &[c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("16", 16.0)], When::Now),
    untested("texture_distance_far_2", "Texture distance, far 2", "Texture detail distance scale, far models, level 2.", 0x550, Kind::F32, &[c("2", 2.0), c("4", 4.0), c("6", 6.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("32", 32.0)], When::Now),
    untested("texture_distance_far_3", "Texture distance, far 3", "Texture detail distance scale, far models, level 3.", 0x554, Kind::F32, &[c("4", 4.0), c("8", 8.0), c("12", 12.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("64", 64.0)], When::Now),
    untested("texture_distance_far_4", "Texture distance, far 4", "Texture detail distance scale, far models, level 4.", 0x558, Kind::F32, &[c("8", 8.0), c("16", 16.0), c("24", 24.0), c("32", 32.0), c("48", 48.0), c("64", 64.0), c("128", 128.0)], When::Now),
    untested("small_cull_threshold", "Small object cull size", "Size under which small objects are not drawn.", 0x55c, Kind::F32, &[c("0", 0.0), c("0.5", 0.5), c("1", 1.0), c("2", 2.0), c("4", 4.0)], When::Now),
    untested("texture_upgrades_a_frame", "Texture upgrades a frame", "Texture detail upgrades the streamer makes a frame at most.", 0x560, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("5", 5.0), c("10", 10.0), c("20", 20.0), c("40", 40.0)], When::Now),
    untested("texture_streaming_quality", "Texture streaming quality", "Quality of texture streaming.", 0x564, Kind::I32, QUALITY, When::Now),
    untested("lens_flares_screen_res_div_exponent", "Lens flare resolution shift", "Resolution of lens flares, as a power-of-two division of the screen.", 0x568, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0)], When::Now),
    untested("people_texture_limit", "People texture limit", "Highest texture quality of people.", 0x57c, Kind::I32, QUALITY, When::Now),
    untested("people_props_texture_limit", "People props texture limit", "Highest texture quality of people's props.", 0x580, Kind::I32, QUALITY, When::Now),
    untested("pom_quality", "Parallax occlusion quality", "Quality of parallax occlusion mapping.", 0x584, Kind::I32, QUALITY, When::Now),
    untested("rt_directional_shadows", "Ray-traced sun shadows", "Ray-traced shadows of the sun.", 0x588, Kind::I32, QUALITY, When::Now),
    untested("rt_local_shadows", "Ray-traced local shadows", "Ray-traced shadows of local lights.", 0x58c, Kind::I32, QUALITY, When::Now),
    untested("rt_lod_light_shadows", "Ray-traced distant lights", "Ray-traced shadows of distant lights.", 0x590, Kind::Bool, SWITCH, When::Now),
    untested("rt_dynamic_shadows", "Ray-traced moving shadows", "Ray-traced shadows of moving objects.", 0x591, Kind::Bool, SWITCH, When::Now),
    untested("shadow_alpha_shadow_quality", "See-through shadow quality", "Quality of shadows of see-through surfaces.", 0x59c, Kind::I32, QUALITY, When::Now),
    untested("shadow_alpha_tinted_shadows", "Tinted see-through shadows", "Tinted shadows of see-through surfaces.", 0x5a0, Kind::Bool, SWITCH, When::Now),
    untested("shadow_grass_shadows", "Grass shadows", "Quality of grass shadows.", 0x5a4, Kind::I32, QUALITY, When::Now),
    untested("shadow_long_shadows", "Long shadows", "Long shadows.", 0x5a8, Kind::Bool, SWITCH, When::Now),
    untested("shadow_particle_shadows", "Particle shadows", "Shadows of particles.", 0x5a9, Kind::Bool, SWITCH, When::Now),
    untested("shadow_soft_shadows", "Soft shadows", "Soft shadows.", 0x5ac, Kind::I32, QUALITY, When::Reset),
    untested("sharpen_intensity", "Sharpening strength (adv.)", "A second sharpening strength, of the advanced part; no reader of it was found.", 0x5b4, Kind::F32, &[c("0", 0.0), c("0.25", 0.25), c("0.5", 0.5), c("0.75", 0.75), c("1", 1.0), c("1.25", 1.25), c("1.5", 1.5), c("2", 2.0)], When::Now),
    untested("ssro_sample_count", "Screen-space samples", "Samples of the screen-space reflection and occlusion.", 0x5b8, Kind::I32, &[c("1", 1.0), c("2", 2.0), c("4", 4.0), c("8", 8.0)], When::Now),
    untested("transfer_queues_enabled", "Transfer queues", "Lets the title use its transfer queues.", 0x5c4, Kind::Bool, SWITCH, When::Now),
    untested("tree_quality", "Tree quality", "Quality of trees.", 0x5c8, Kind::I32, QUALITY, When::Now),
    untested("tree_tessellation_enabled", "Tree tessellation", "Tessellation of trees.", 0x5cc, Kind::Bool, SWITCH, When::Now),
    untested("imposter_quality", "Imposter quality", "Quality of imposters (flat stand-ins for distant objects).", 0x5d0, Kind::I32, QUALITY, When::Now),
    untested("vehicle_lod_bias", "Vehicle detail bias", "Detail bias of vehicles.", 0x5d4, Kind::F32, &[c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
    untested("vehicle_texture_limit", "Vehicle texture limit", "Highest texture quality of vehicles.", 0x5d8, Kind::I32, QUALITY, When::Now),
    untested("vehicle_hd_count", "High-detail vehicles", "Vehicles in high detail at once.", 0x5dc, Kind::I32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0), c("4", 4.0), c("6", 6.0), c("8", 8.0)], When::Now),
    untested("volumetrics_lighting_quality", "Volumetric lighting quality", "Quality of the lighting of volumetric effects.", 0x5e0, Kind::I32, QUALITY, When::Reset),
    untested("volumetrics_raymarch_resolution_unclamped", "Volumetric full resolution", "Ray marching of volumetric effects at an unclamped resolution.", 0x5e8, Kind::Bool, SWITCH, When::Reset),
    untested("water_lighting_quality", "Water lighting quality", "Quality of the lighting of water.", 0x5ec, Kind::I32, QUALITY, When::Reset),
    untested("water_reflection_res_x", "Water reflection width", "Width of the water reflection.", 0x5f0, Kind::I32, &[c("256", 256.0), c("512", 512.0), c("1024", 1024.0), c("2048", 2048.0)], When::Now),
    untested("water_reflection_res_y", "Water reflection height", "Height of the water reflection.", 0x5f4, Kind::I32, &[c("128", 128.0), c("256", 256.0), c("512", 512.0), c("1024", 1024.0)], When::Now),
    untested("water_reflection_ssr", "Water screen-space reflection", "Screen-space reflections on water.", 0x5f8, Kind::Bool, SWITCH, When::Now),
    untested("water_simulation_quality", "Water simulation quality", "Quality of the water simulation.", 0x604, Kind::I32, QUALITY, When::Reset),
    untested("water_surface_wave_sim_quality", "Water wave simulation", "Quality of the water surface wave simulation.", 0x608, Kind::I32, QUALITY, When::Now),
    untested("water_tessellation_quality", "Water tessellation", "Tessellation of water.", 0x60c, Kind::I32, QUALITY, When::Now),
    untested("weapon_texture_limit", "Weapon texture limit", "Highest texture quality of weapons.", 0x610, Kind::I32, QUALITY, When::Now),
    untested("world_height_shadow_quality", "Height-map shadow quality", "Quality of the world height-map shadows.", 0x614, Kind::F32, &[c("0", 0.0), c("1", 1.0), c("2", 2.0), c("3", 3.0)], When::Now),
    untested("map_msaa", "Map multisampling", "Multisampling of the map.", 0x618, Kind::Bool, SWITCH, When::Now),
    untested("vrs_enabled", "Variable-rate shading", "Variable-rate shading.", 0x619, Kind::Bool, SWITCH, When::Now),
    untested("timecycle_quality", "Time-of-day quality", "Quality of the time-of-day effects.", 0x61c, Kind::I32, QUALITY, When::Now),
    untested("texture_level_bias", "Texture level bias", "Texture level bias added by hand (below 0 sharper, above 0 blurrier).", 0x620, Kind::F32, &[c("-2", -2.0), c("-1", -1.0), c("-0.5", -0.5), c("0", 0.0), c("0.5", 0.5), c("1", 1.0)], When::Now),
];

// ------------------------------------------------------- launcher manifest

/// How a launcher draws a setting's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    /// A switch: [`LauncherSetting::on`] or [`LauncherSetting::off`].
    Bool,
    /// A whole number between [`LauncherSetting::min`] and
    /// [`LauncherSetting::max`], in steps of [`LauncherSetting::step`].
    Int,
    /// A number between the same bounds, in steps of the same size.
    Float,
    /// One of [`LauncherSetting::choices`].
    Choice,
    /// Free text.
    Text,
}

impl ValueKind {
    /// The kind's name in the manifest.
    pub const fn as_str(self) -> &'static str {
        match self {
            ValueKind::Bool => "bool",
            ValueKind::Int => "int",
            ValueKind::Float => "float",
            ValueKind::Choice => "choice",
            ValueKind::Text => "string",
        }
    }
}

/// One value of a [`LauncherSetting`] that offers a list.
#[derive(Debug, Clone, Copy)]
pub struct LauncherChoice {
    /// The value written to the environment.
    pub value: &'static str,
    /// The label's i18n key, or `""` for the value shown as it is.
    pub label: &'static str,
}

/// A setting a launcher offers, as the layer reads it: the environment
/// variable, how to draw the value, and the value the layer behaves as
/// when the variable is unset.
#[derive(Debug, Clone, Copy)]
pub struct LauncherSetting {
    /// The launcher's stable id, the key it keeps the value under.
    pub key: &'static str,
    /// The environment variable that sets the option.
    pub env: &'static str,
    pub kind: ValueKind,
    /// The launcher's page (tab).
    pub page: &'static str,
    /// The label's i18n key, or `""` where the layer has no translation.
    pub label: &'static str,
    /// What it does, in one line.
    pub about: &'static str,
    /// The values offered; empty for the numeric and text kinds.
    pub choices: &'static [LauncherChoice],
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    /// The value offered before the user changes it; `""` leaves the
    /// variable unset, which is the layer's own default.
    pub default: &'static str,
    pub unit: &'static str,
    /// A switch's on and off values; `""` for every other kind.
    pub on: &'static str,
    pub off: &'static str,
    /// When a change reaches the game, where the layer knows.
    pub when: Option<When>,
}

const fn choice(value: &'static str) -> LauncherChoice {
    LauncherChoice { value, label: "" }
}

const fn combo(
    key: &'static str,
    env: &'static str,
    page: &'static str,
    label: &'static str,
    about: &'static str,
    choices: &'static [LauncherChoice],
    default: &'static str,
    when: When,
) -> LauncherSetting {
    LauncherSetting {
        key,
        env,
        kind: ValueKind::Choice,
        page,
        label,
        about,
        choices,
        min: None,
        max: None,
        step: None,
        default,
        unit: "",
        on: "",
        off: "",
        when: Some(when),
    }
}

const fn toggle(
    key: &'static str,
    env: &'static str,
    page: &'static str,
    label: &'static str,
    about: &'static str,
    default: &'static str,
    on: &'static str,
    off: &'static str,
    when: When,
) -> LauncherSetting {
    LauncherSetting {
        key,
        env,
        kind: ValueKind::Bool,
        page,
        label,
        about,
        choices: &[],
        min: None,
        max: None,
        step: None,
        default,
        unit: "",
        on,
        off,
        when: Some(when),
    }
}

const fn int_slider(
    key: &'static str,
    env: &'static str,
    page: &'static str,
    label: &'static str,
    about: &'static str,
    min: f64,
    max: f64,
    step: f64,
    default: &'static str,
    unit: &'static str,
    when: When,
) -> LauncherSetting {
    LauncherSetting {
        key,
        env,
        kind: ValueKind::Int,
        page,
        label,
        about,
        choices: &[],
        min: Some(min),
        max: Some(max),
        step: Some(step),
        default,
        unit,
        on: "",
        off: "",
        when: Some(when),
    }
}

const fn float_slider(
    key: &'static str,
    env: &'static str,
    page: &'static str,
    label: &'static str,
    about: &'static str,
    min: f64,
    max: f64,
    step: f64,
    default: &'static str,
    unit: &'static str,
    when: When,
) -> LauncherSetting {
    LauncherSetting {
        key,
        env,
        kind: ValueKind::Float,
        page,
        label,
        about,
        choices: &[],
        min: Some(min),
        max: Some(max),
        step: Some(step),
        default,
        unit,
        on: "",
        off: "",
        when: Some(when),
    }
}

/// A setting whose values carry a unit.
const fn with_unit(mut s: LauncherSetting, unit: &'static str) -> LauncherSetting {
    s.unit = unit;
    s
}

const FRAME_RATES: &[LauncherChoice] = &[choice("30"), choice("40"), choice("60")];
const CARD_TARGETS: &[LauncherChoice] = &[
    choice(""),
    choice("7000"),
    choice("7500"),
    choice("8000"),
    choice("8500"),
    choice("9000"),
    choice("9500"),
];
const SKIP_BINK: &[LauncherChoice] = &[choice("0"), choice("1"), choice("all")];
const LANGUAGES: &[LauncherChoice] = &[
    choice("auto"),
    choice("en"),
    choice("zh-CN"),
    choice("zh-TW"),
    choice("de"),
    choice("fr"),
    choice("es"),
    choice("it"),
    choice("pl"),
    choice("pt-BR"),
    choice("ru"),
    choice("tr"),
];
const REFLEX_MODES: &[LauncherChoice] = &[choice("off"), choice("on"), choice("boost")];
const DISPLAY_MODES: &[LauncherChoice] = &[
    choice("windowed"),
    choice("borderless"),
    choice("fullscreen"),
];
const RESOLUTIONS: &[LauncherChoice] = &[
    choice(""),
    choice("1920x1080"),
    choice("2560x1440"),
    choice("3840x2160"),
    choice("3440x1440"),
    choice("5120x1440"),
    choice("1664x936"),
    choice("1280x720"),
];
const EXPOSURES: &[LauncherChoice] = &[
    choice(""),
    choice("-2.0"),
    choice("-1.5"),
    choice("-1.0"),
    choice("-0.75"),
    choice("-0.5"),
    choice("-0.25"),
    choice("0.0"),
    choice("+0.25"),
    choice("+0.5"),
    choice("+0.75"),
    choice("+1.0"),
    choice("+1.5"),
    choice("+2.0"),
];
const PERF_OVERLAYS: &[LauncherChoice] =
    &[choice(""), choice("off"), choice("mini"), choice("medium")];
const HUD_PLACEMENTS: &[LauncherChoice] = &[choice("centered"), choice("screen edges")];
const HUD_SCALES: &[LauncherChoice] = &[
    choice("50%"),
    choice("75%"),
    choice("100%"),
    choice("125%"),
    choice("150%"),
];
const UPSCALERS: &[LauncherChoice] = &[
    choice(""),
    choice("off"),
    choice("dlss"),
    choice("fsr"),
    choice("dittosr"),
    choice("dlss-rr"),
];
const UPSCALER_MODES: &[LauncherChoice] = &[
    choice(""),
    choice("native"),
    choice("ultra quality"),
    choice("quality"),
    choice("balanced"),
    choice("performance"),
    choice("ultra performance"),
];
const SHARPENING: &[LauncherChoice] = &[
    choice(""),
    choice("off"),
    choice("0.1"),
    choice("0.2"),
    choice("0.3"),
    choice("0.4"),
    choice("0.5"),
    choice("0.6"),
    choice("0.7"),
    choice("0.8"),
    choice("0.9"),
    choice("1"),
];
const DLSS_PRESETS: &[LauncherChoice] = &[
    choice(""),
    choice("A"),
    choice("B"),
    choice("C"),
    choice("D"),
    choice("E"),
    choice("F"),
    choice("G"),
    choice("H"),
    choice("I"),
    choice("J"),
    choice("K"),
    choice("L"),
    choice("M"),
    choice("N"),
    choice("O"),
];
const FRAME_GENERATIONS: &[LauncherChoice] = &[
    choice("off"),
    choice("2x"),
    choice("3x"),
    choice("4x"),
    choice("5x"),
    choice("6x"),
];
const FRAME_GENERATORS: &[LauncherChoice] = &[
    choice(""),
    choice("dlss"),
    choice("fsr"),
    choice("mvfg"),
    choice("ditto"),
];
const TEXTURE_DETAILS: &[LauncherChoice] = &[
    choice(""),
    choice("full"),
    choice("1 level down"),
    choice("2 levels down"),
];
const PROMPTS: &[LauncherChoice] = &[
    choice("auto"),
    choice("xbox"),
    choice("playstation"),
    choice("keys"),
];
const DS_SWITCH: &[LauncherChoice] = &[choice("auto"), choice("1"), choice("0")];
const LIGHTBARS: &[LauncherChoice] = &[
    choice(""),
    choice("off"),
    choice("blue"),
    choice("red"),
    choice("amber"),
    choice("magenta"),
    choice("white"),
];
const VEHICLE_CENTERS: &[LauncherChoice] = &[choice(""), choice("1"), choice("auto"), choice("0")];
const KEYBOARD_DRIVING: &[LauncherChoice] = &[choice(""), choice("1"), choice("0")];
const PRELOAD_THREADS: &[LauncherChoice] = &[
    choice(""),
    choice("low"),
    choice("medium"),
    choice("high"),
    choice("max"),
];
const DSTORAGE_WORKERS: &[LauncherChoice] = &[
    choice(""),
    choice("4"),
    choice("6"),
    choice("8"),
    choice("12"),
    choice("16"),
    choice("24"),
];
const DSTORAGE_STAGING: &[LauncherChoice] = &[
    choice(""),
    choice("32"),
    choice("64"),
    choice("128"),
    choice("256"),
];
const LOG_LEVELS: &[LauncherChoice] = &[choice("info"), choice("warn,larp=debug")];

/// Every setting a launcher offers, in page order: the environment
/// variables the launcher writes, their values and their defaults. The
/// command `larp settings --json` prints this list.
///
/// The options the settings file and the in-game menu share with a
/// variable are the ones in [`SETTINGS`] with that `env`; the rest live
/// only in the environment and are registered here so that a launcher can
/// offer them too.
pub const LAUNCHER_SETTINGS: &[LauncherSetting] = &[
    // general
    combo(
        "frame_rate",
        "LARP_FRAME_RATE",
        "general",
        "setting.frame_rate.label",
        "Frames a second the title aims for.",
        FRAME_RATES,
        "",
        When::Now,
    ),
    with_unit(
        combo(
            "card_target",
            "LARP_CARD_TARGET_MB",
            "general",
            "",
            "The card memory the layer aims to stay under, in MB. Empty: the card's budget less a sixteenth.",
            CARD_TARGETS,
            "",
            When::Now,
        ),
        "MB",
    ),
    toggle(
        "reflex_sleep",
        "LARP_REFLEX_SLEEP",
        "general",
        "",
        "The driver's sleep before the game tick. Off keeps Reflex and its frame-generation markers without it.",
        "on",
        "on",
        "off",
        When::Now,
    ),
    combo(
        "skip_bink",
        "LARP_SKIP_BINK",
        "general",
        "",
        "Skip the title's Bink movies: none, once, or all.",
        SKIP_BINK,
        "0",
        When::Now,
    ),
    combo(
        "game_language",
        "LARP_LANGUAGE",
        "general",
        "setting.language.label",
        "Display language for the menu, performance overlay and advisor.",
        LANGUAGES,
        "auto",
        When::Now,
    ),
    combo(
        "reflex",
        "LARP_REFLEX",
        "general",
        "setting.reflex.label",
        "The driver starts each frame's game tick as late as the card can take it; boost also holds the highest clock.",
        REFLEX_MODES,
        "on",
        When::Now,
    ),
    toggle(
        "mfg_unlocker",
        "LARP_MFG_UNLOCKER",
        "general",
        "",
        "The layer's own frame-generation unlocker (RTX 40/50), in place of an external mfg\\winmm.dll.",
        "0",
        "1",
        "0",
        When::Start("the unlocker's gate is patched once, at the device's start"),
    ),
    // display
    combo(
        "display_mode",
        "LARP_DISPLAY_MODE",
        "display",
        "",
        "How the title's window is presented.",
        DISPLAY_MODES,
        "windowed",
        When::Start("the window is made once, at start"),
    ),
    combo(
        "resolution",
        "LARP_RESOLUTION",
        "display",
        "setting.resolution.label",
        "Output size the title renders at. Empty: the title's own.",
        RESOLUTIONS,
        "",
        When::Start("the title makes its window and back buffers at this size once, at start"),
    ),
    toggle(
        "hdr",
        "LARP_HDR",
        "display",
        "",
        "HDR10 presentation on a display in HDR mode.",
        "0",
        "1",
        "0",
        When::Start("the swap chain's colour space is chosen at start"),
    ),
    combo(
        "exposure",
        "LARP_EXPOSURE",
        "display",
        "setting.exposure.label",
        "Live brightness offset in EV for the finished picture (-2.0 to +2.0).",
        EXPOSURES,
        "",
        When::Now,
    ),
    combo(
        "perf_overlay",
        "LARP_PERF_OVERLAY",
        "display",
        "",
        "The performance overlay shown at the start: off, small, or medium.",
        PERF_OVERLAYS,
        "",
        When::Now,
    ),
    toggle(
        "no_tearing",
        "LARP_NO_TEARING",
        "display",
        "",
        "A swap chain that may present without waiting for the display's refresh.",
        "0",
        "1",
        "0",
        When::Start("the swap chain's flags are chosen at start"),
    ),
    combo(
        "hud_placement",
        "LARP_HUD_PLACEMENT",
        "display",
        "setting.hud_placement.label",
        "Experimental radar placement on native ultrawide output.",
        HUD_PLACEMENTS,
        "centered",
        When::Now,
    ),
    combo(
        "hud_scale",
        "LARP_HUD_SCALE",
        "display",
        "setting.hud_scale.label",
        "Experimental radar size, anchored at the bottom left.",
        HUD_SCALES,
        "100%",
        When::Now,
    ),
    toggle(
        "first_person",
        "LARP_FIRST_PERSON",
        "display",
        "setting.first_person.label",
        "The view from the character's eyes, on foot and driving. F7 switches it too.",
        "0",
        "1",
        "0",
        When::Now,
    ),
    // graphics
    combo(
        "upscaler",
        "LARP_UPSCALER",
        "graphics",
        "setting.upscaler.label",
        "What upscales the picture: DLSS, FSR or DittoSR, in place of the title's own. Empty: the layer's choice.",
        UPSCALERS,
        "",
        When::Reset,
    ),
    combo(
        "upscaler_scale",
        "LARP_UPSCALER_SCALE",
        "graphics",
        "setting.upscaler_mode.label",
        "Render size while an upscaler is on, each side as a part of the output's.",
        UPSCALER_MODES,
        "",
        When::Reset,
    ),
    combo(
        "sharpening",
        "LARP_SHARPENING",
        "graphics",
        "setting.upscaler_sharpening.label",
        "Sharpening of the upscaled picture.",
        SHARPENING,
        "",
        When::Now,
    ),
    combo(
        "dlss_preset",
        "LARP_DLSS_PRESET",
        "graphics",
        "",
        "The DLSS preset asked of NGX: A to O, or blank for the layer's default (M).",
        DLSS_PRESETS,
        "",
        When::Start("NGX reads the preset once, when it starts"),
    ),
    combo(
        "frame_generation",
        "LARP_FRAME_GENERATION",
        "graphics",
        "setting.frame_generation.label",
        "Pictures generated between the title's frames (2x to 6x).",
        FRAME_GENERATIONS,
        "off",
        When::Now,
    ),
    combo(
        "frame_generator",
        "LARP_FRAME_GENERATOR",
        "graphics",
        "setting.frame_generator.label",
        "What generates the pictures between the title's frames. Empty: the layer's choice.",
        FRAME_GENERATORS,
        "",
        When::Now,
    ),
    combo(
        "texture_detail",
        "LARP_TEXTURE_DETAIL",
        "graphics",
        "setting.texture_detail.label",
        "Streamed textures one or two levels coarser than the title asks for.",
        TEXTURE_DETAILS,
        "",
        When::Now,
    ),
    toggle(
        "stretch",
        "LARP_STRETCH",
        "graphics",
        "",
        "Stretch the picture to the output when the aspect ratios differ.",
        "0",
        "1",
        "0",
        When::Start("the render targets are sized at start"),
    ),
    // input
    combo(
        "prompts",
        "LARP_PROMPTS",
        "input",
        "",
        "The prompt icons' style.",
        PROMPTS,
        "auto",
        When::Now,
    ),
    toggle(
        "prompt_icons",
        "LARP_PROMPT_ICONS",
        "input",
        "",
        "The keyboard and mouse's native key icons in place of the pad's pictures.",
        "off",
        "native",
        "off",
        When::Start("the prompt hooks are placed once, at start"),
    ),
    float_slider(
        "mouse_sens",
        "LARP_MOUSE_SENS",
        "input",
        "",
        "Look sensitivity of the mouse.",
        0.1,
        3.0,
        0.05,
        "1.0",
        "\u{00d7}",
        When::Now,
    ),
    float_slider(
        "ads_sens",
        "LARP_ADS_SENS",
        "input",
        "",
        "Look sensitivity while aiming down sights.",
        0.1,
        3.0,
        0.05,
        "1.0",
        "\u{00d7}",
        When::Now,
    ),
    float_slider(
        "walk_scale",
        "LARP_WALK_SCALE",
        "input",
        "",
        "The left stick's length while the walk key is held.",
        0.1,
        1.0,
        0.05,
        "0.4",
        "\u{00d7}",
        When::Now,
    ),
    toggle(
        "invert_y",
        "LARP_MOUSE_INVERT_Y",
        "input",
        "",
        "Invert the mouse's vertical look.",
        "0",
        "1",
        "0",
        When::Now,
    ),
    toggle(
        "wheel_invert",
        "LARP_WHEEL_SCROLL_INVERT",
        "input",
        "",
        "Invert the mouse wheel's direction.",
        "0",
        "1",
        "0",
        When::Now,
    ),
    combo(
        "ds_triggers",
        "LARP_DS_TRIGGERS",
        "input",
        "",
        "DualSense adaptive triggers: auto (on when a pad is connected), on, or off.",
        DS_SWITCH,
        "auto",
        When::Now,
    ),
    combo(
        "ds_haptics",
        "LARP_DS_HAPTICS",
        "input",
        "",
        "DualSense haptics: auto (on when a PlayStation pad is connected), on, or off.",
        DS_SWITCH,
        "auto",
        When::Now,
    ),
    combo(
        "ds_lightbar",
        "LARP_DS_LIGHTBAR",
        "input",
        "",
        "The DualSense's light bar: the title's dynamic colours, off, or a fixed colour.",
        LIGHTBARS,
        "",
        When::Now,
    ),
    combo(
        "vehicle_center",
        "LARP_VEHICLE_AUTO_CENTER",
        "input",
        "",
        "Centre the camera behind the car, always, by speed, or never.",
        VEHICLE_CENTERS,
        "",
        When::Now,
    ),
    combo(
        "keyboard_driving",
        "LARP_KEYBOARD_DRIVING",
        "input",
        "",
        "W/S as throttle and brake in cars, boats and bikes.",
        KEYBOARD_DRIVING,
        "",
        When::Start("the driving bindings are made once, at start"),
    ),
    // performance
    combo(
        "preload_threads",
        "LARP_PRELOAD_THREADS",
        "performance",
        "",
        "Preload workers: the layer's choice, low, medium, high, or one per core.",
        PRELOAD_THREADS,
        "",
        When::Start("the preload's workers are started once, at start"),
    ),
    combo(
        "dstorage_workers",
        "LARP_DSTORAGE_WORKERS",
        "performance",
        "",
        "DirectStorage workers.",
        DSTORAGE_WORKERS,
        "",
        When::Start("the storage queues' workers are started once, at start"),
    ),
    combo(
        "dstorage_staging",
        "LARP_DSTORAGE_STAGING_MB",
        "performance",
        "",
        "DirectStorage staging buffer, in MB.",
        DSTORAGE_STAGING,
        "",
        When::Start("the storage queues' buffers are made once, at start"),
    ),
    int_slider(
        "pipeline_wait",
        "LARP_PIPELINE_WAIT_MS",
        "performance",
        "",
        "Opt-in per-frame wait budget for graphics pipelines, in ms.",
        0.0,
        24.0,
        1.0,
        "0",
        " ms",
        When::Now,
    ),
    int_slider(
        "memcheck_ttl",
        "LARP_MEMCHECK_TTL_MS",
        "performance",
        "",
        "How long a checked memory region stays kept, in ms. 0: no cache.",
        0.0,
        5000.0,
        250.0,
        "1000",
        " ms",
        When::Now,
    ),
    toggle(
        "retire_thread",
        "LARP_RETIRE_THREAD",
        "performance",
        "",
        "Retire graphics objects on a thread of their own instead of inline.",
        "1",
        "1",
        "0",
        When::Now,
    ),
    toggle(
        "residency",
        "LARP_RESIDENCY_PRIORITY",
        "performance",
        "",
        "Raise the process's memory residency priority.",
        "0",
        "1",
        "0",
        When::Start("the process's priority is set once, at start"),
    ),
    toggle(
        "copy_merge",
        "LARP_COPY_MERGE",
        "performance",
        "",
        "Merge copy-only command lists.",
        "0",
        "1",
        "0",
        When::Now,
    ),
    toggle(
        "keep_drawn",
        "LARP_KEEP_DRAWN_PIPELINES",
        "performance",
        "",
        "Keep graphics pipelines that earlier runs drew with resident.",
        "1",
        "1",
        "0",
        When::Now,
    ),
    toggle(
        "nvapi_cvv",
        "LARP_CVV",
        "performance",
        "setting.nvapi_cvv.label",
        "Opt-in NVIDIA NVAPI CPU-visible VRAM where the card has an expanded BAR1.",
        "0",
        "1",
        "0",
        When::Start("host GPU upload buffers are chosen once at device startup"),
    ),
    // diagnostics
    combo(
        "log_level",
        "LARP_LOG",
        "diagnostics",
        "",
        "The log's filter: information only, or with the layer's debug lines.",
        LOG_LEVELS,
        "info",
        When::Start("the log's filter is read once, at start"),
    ),
    toggle(
        "card_times",
        "LARP_CARD_TIMES",
        "diagnostics",
        "",
        "Per-frame GPU timing in the log.",
        "0",
        "1",
        "0",
        When::Now,
    ),
    toggle(
        "dred",
        "LARP_D3D12_DRED",
        "diagnostics",
        "",
        "D3D12 device-removed data, kept for a crash report.",
        "0",
        "1",
        "0",
        When::Start("device-removed debugging is enabled once, at device startup"),
    ),
    toggle(
        "frame_ring",
        "LARP_FRAME_RING",
        "diagnostics",
        "",
        "Keep a ring of recent frames for a capture.",
        "0",
        "1",
        "0",
        When::Now,
    ),
];

/// Every setting a launcher offers, in page order: [`LAUNCHER_SETTINGS`].
pub fn launcher_settings() -> &'static [LauncherSetting] {
    LAUNCHER_SETTINGS
}
#[cfg(test)]
mod renamed_tests {
    use super::{RENAMED_KEYS, SETTINGS, renamed_key};

    #[test]
    fn a_renamed_key_leads_to_an_option_and_its_old_key_is_no_option() {
        for &(old, new) in RENAMED_KEYS {
            assert!(SETTINGS.iter().any(|s| s.key == new), "{new} is no option");
            assert!(SETTINGS.iter().all(|s| s.key != old), "{old} is still an option");
            assert_eq!(renamed_key(old), Some(new));
        }
        assert_eq!(renamed_key("texture_distance_all"), None);
    }

    #[test]
    fn a_texture_distance_key_spells_its_label() {
        // "Texture distance, high mat." is texture_distance_high_mat.
        for s in SETTINGS.iter().filter(|s| s.label.starts_with("Texture distance, ")) {
            let tail: String = s.label["Texture distance, ".len()..]
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                .collect();
            let tail = tail.trim_matches('_');
            assert_eq!(s.key, format!("texture_distance_{tail}"), "{}", s.label);
        }
    }
}
#[cfg(test)]
mod launcher_tests {
    use super::{LAUNCHER_SETTINGS, SETTINGS, ValueKind};
    use std::collections::HashSet;

    #[test]
    fn every_launcher_key_and_environment_variable_is_unique() {
        let mut keys = HashSet::new();
        let mut envs = HashSet::new();
        for s in LAUNCHER_SETTINGS {
            assert!(keys.insert(s.key), "{} twice", s.key);
            assert!(!s.env.is_empty(), "{} has no environment variable", s.key);
            assert!(envs.insert(s.env), "{} twice", s.env);
        }
    }

    #[test]
    fn every_kind_has_the_fields_it_needs() {
        let pages = [
            "general",
            "display",
            "graphics",
            "input",
            "performance",
            "diagnostics",
        ];
        for s in LAUNCHER_SETTINGS {
            assert!(pages.contains(&s.page), "{}: page {}", s.key, s.page);
            match s.kind {
                ValueKind::Bool => {
                    assert!(s.choices.is_empty(), "{}: a switch offers no list", s.key);
                    assert!(
                        s.min.is_none() && s.max.is_none() && s.step.is_none(),
                        "{}: a switch has no bounds",
                        s.key
                    );
                    assert_ne!(s.on, s.off, "{}: on and off are the same", s.key);
                    assert!(
                        s.default.is_empty() || s.default == s.on || s.default == s.off,
                        "{}: default {} is neither on nor off",
                        s.key,
                        s.default
                    );
                }
                ValueKind::Choice => {
                    assert!(s.choices.len() >= 2, "{}: one choice", s.key);
                    let mut values = HashSet::new();
                    for c in s.choices {
                        assert!(
                            values.insert(c.value),
                            "{}: choice {} twice",
                            s.key,
                            c.value
                        );
                    }
                    assert!(
                        s.default.is_empty() || values.contains(s.default),
                        "{}: default {} is no choice",
                        s.key,
                        s.default
                    );
                    assert!(
                        s.min.is_none() && s.max.is_none() && s.step.is_none(),
                        "{}: a list has no bounds",
                        s.key
                    );
                }
                ValueKind::Int | ValueKind::Float => {
                    assert!(s.choices.is_empty(), "{}: a slider offers no list", s.key);
                    let (min, max, step) = (s.min.unwrap(), s.max.unwrap(), s.step.unwrap());
                    assert!(min <= max, "{}: min above max", s.key);
                    assert!(step > 0.0, "{}: step {}", s.key, step);
                    if !s.default.is_empty() {
                        let v: f64 = s
                            .default
                            .parse()
                            .unwrap_or_else(|_| panic!("{}: default {}", s.key, s.default));
                        assert!(
                            v >= min && v <= max,
                            "{}: default {} outside {}..={}",
                            s.key,
                            v,
                            min,
                            max
                        );
                        let steps = (v - min) / step;
                        assert!(
                            (steps - steps.round()).abs() < 1e-9,
                            "{}: default {} off the step",
                            s.key,
                            v
                        );
                    }
                }
                ValueKind::Text => {
                    assert!(s.choices.is_empty(), "{}: text offers no list", s.key);
                    assert!(
                        s.min.is_none() && s.max.is_none() && s.step.is_none(),
                        "{}: text has no bounds",
                        s.key
                    );
                }
            }
        }
    }

    /// Every variable the settings file and the menu register is in the
    /// launcher's list too, with the values the registry offers.
    #[test]
    fn the_manifest_covers_every_registered_environment_variable() {
        for setting in SETTINGS.iter().filter(|s| s.env.is_some()) {
            let env = setting.env.unwrap();
            let manifest = LAUNCHER_SETTINGS
                .iter()
                .find(|s| s.env == env)
                .unwrap_or_else(|| panic!("{env} is not in the launcher's manifest"));
            if !setting.choices.is_empty() && manifest.kind != ValueKind::Bool {
                let offered: Vec<&str> = manifest.choices.iter().map(|c| c.value).collect();
                // The manifest may add the layer's own "auto" (unset) value,
                // but every value of the registry must be offered.
                for c in setting.choices {
                    assert!(
                        offered.contains(&c.text),
                        "{env}: {} is not offered",
                        c.text
                    );
                }
            }
        }
    }

    #[test]
    fn the_launcher_variables_the_reports_named_are_there() {
        for env in [
            "LARP_CARD_TARGET_MB",
            "LARP_DLSS_PRESET",
            "LARP_FRAME_GENERATION",
            "LARP_FRAME_RATE",
            "LARP_REFLEX_SLEEP",
            "LARP_MFG_UNLOCKER",
        ] {
            assert!(
                LAUNCHER_SETTINGS.iter().any(|s| s.env == env),
                "{env} missing"
            );
        }
    }

    #[test]
    fn every_label_is_an_existing_message() {
        for s in LAUNCHER_SETTINGS.iter().filter(|s| !s.label.is_empty()) {
            assert!(
                larp_core::i18n::lookup(s.label).is_some(),
                "{}: no message {}",
                s.key,
                s.label
            );
        }
    }
}
