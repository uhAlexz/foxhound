//! An upscaling of our own in place of the title's FidelityFX one, for a
//! scene smaller than the title's shipping FSR4 takes
//! (`VICTORY_OWN_UPSCALE=1`, or `VICTORY_FSR_SMALL_SCENE=3` with `VICTORY_FSR_PATH=1`; off by default,
//! not run): one compute pass at the place of the title's dispatch
//! (`crate::list::external`, as DLSS has it) reads the colour's render
//! rectangle with a linear filter, at the place the frame's jitter moved it
//! from, and writes the output. Nothing of the frames before is read: no
//! anti-aliasing over time, which the title's upscaler does, so edges
//! shimmer more than with it. Depth, motion vectors and the masks are not
//! read. (`VICTORY_OWN_UPSCALE=2` bounds single bright texels;
//! `VICTORY_OWN_UPSCALE=3` reads the frame before by the motion vectors:
//! [`OVER_TIME`].)

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::streamline::{COLOUR, MOTION, OUTPUT, Upscale};

const SHADER: &str = r#"
#define RS "RootConstants(num32BitConstants=9, b0), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), StaticSampler(s0, filter=FILTER_MIN_MAG_LINEAR_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
cbuffer Sizes : register(b0) {
    float2 render;   // the rectangle of the colour that holds the scene, in texels
    float2 texel;    // one texel of the colour, in its coordinates
    float2 jitter;   // added to a place in the scene, in texels
    float2 scale;    // output pixels to texels
    float specks;    // a texel is no brighter than this multiple of those around it (0: as it is)
};
Texture2D<float4> colour : register(t0);
RWTexture2D<float4> output : register(u0);
SamplerState linear_clamp : register(s0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    float2 at = (float2(id.xy) + 0.5) * scale + jitter;
    at = clamp(at, 0.5, render - 0.5);
    float4 c = colour.SampleLevel(linear_clamp, at * texel, 0);
    if (specks > 0.0) {
        // Single bright texels (rays' noise that nothing over time smooths
        // here): bounded by the brightest of eight texels two away.
        static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
        int2 p = int2(at);
        int2 last = int2(render) - 1;
        float around = 0.0;
        for (int y = -2; y <= 2; y += 2) for (int x = -2; x <= 2; x += 2) {
            if (x == 0 && y == 0) continue;
            float3 n = colour.Load(int3(clamp(p + int2(x, y), int2(0, 0), last), 0)).rgb;
            around = max(around, dot(max(n, 0.0), LUMA));
        }
        float has = dot(max(c.rgb, 0.0), LUMA);
        float most = specks * around + 0.02;
        if (has > most) c.rgb *= most / has;
    }
    output[id.xy] = c;
}
"#;

/// The eight constants of [`SHADER`] for a scene of `render` texels in a
/// colour texture of `texture` texels, upscaled to `output` pixels, with
/// the frame's `jitter` in texels counted `sign` times.
fn constants(render: [u32; 2], texture: [u32; 2], output: [u32; 2], jitter: [f32; 2], sign: f32) -> [f32; 8] {
    let [rw, rh] = render.map(|v| v as f32);
    [
        rw,
        rh,
        1.0 / texture[0].max(1) as f32,
        1.0 / texture[1].max(1) as f32,
        jitter[0] * sign,
        jitter[1] * sign,
        rw / output[0].max(1) as f32,
        rh / output[1].max(1) as f32,
    ]
}

/// How the frame's jitter is counted (`VICTORY_OWN_UPSCALE_JITTER`): `1`
/// added (the default: a texel's centre shows the scene that much before
/// it, as FidelityFX says it), `-1` taken off, `0` left out. A picture
/// that trembles by a pixel with one is tried with another.
fn jitter_sign() -> f32 {
    static SIGN: OnceLock<f32> = OnceLock::new();
    *SIGN.get_or_init(|| match std::env::var("VICTORY_OWN_UPSCALE_JITTER").as_deref().map(str::trim) {
        Ok("0") => 0.0,
        Ok("-1") => -1.0,
        _ => 1.0,
    })
}

/// `VICTORY_OWN_UPSCALE=2` (off by default): single texels brighter than
/// twice the brightest around them are brought down to that. The title's
/// upscaler smooths the noise of its rays' passes over frames; this pass
/// reads one frame, and on an RTX 3050 the noise showed as white specks.
/// Small true lights (a far lamp of one texel) are dimmed with them.
fn specks() -> f32 {
    static SET: OnceLock<f32> = OnceLock::new();
    *SET.get_or_init(|| if std::env::var("VICTORY_OWN_UPSCALE").as_deref().map(str::trim) == Ok("2") { 2.0 } else { 0.0 })
}

/// `VICTORY_OWN_UPSCALE=3` (off by default, not run): the output is the
/// frame before's, brought to where the title's motion vectors say it was
/// and held within what the scene shows around the place now, with a
/// tenth of this frame's scene added. The frames' jitter then adds up to
/// more detail than one frame of a small scene has, and the noise of the
/// rays' passes is averaged, as the title's upscaler does both (with far
/// more care: this is one pass). Two textures of ours of the output's
/// size hold the frames before in turn.
const OVER_TIME: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0, numDescriptors=3)), DescriptorTable(UAV(u0, numDescriptors=2)), StaticSampler(s0, filter=FILTER_MIN_MAG_LINEAR_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
cbuffer Sizes : register(b0) {
    float2 render;   // the rectangle of the colour that holds the scene, in texels
    float2 texel;    // one texel of the colour, in its coordinates
    float2 jitter;   // added to a place in the scene, in texels
    float2 scale;    // output pixels to texels
    float2 moved;    // a motion vector to a share of the picture
    float2 vectors;  // the motion vectors' rectangle, in texels
    float2 pixel;    // one output pixel, as a share of the picture
    float fresh;     // this frame's share (1: nothing of the frames before)
    float specks;    // a texel is no brighter than this multiple of those around it
};
Texture2D<float4> colour : register(t0);
Texture2D<float4> motion : register(t1);
Texture2D<float4> before : register(t2);
RWTexture2D<float4> output : register(u0);
RWTexture2D<float4> kept : register(u1);
SamplerState linear_clamp : register(s0);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    float2 at = (float2(id.xy) + 0.5) * scale + jitter;
    at = clamp(at, 0.5, render - 0.5);
    float4 c = colour.SampleLevel(linear_clamp, at * texel, 0);
    // What the scene shows around the place: the frame before is held
    // within it, so what has moved away leaves no trail.
    int2 p = int2(at);
    int2 last = int2(render) - 1;
    float3 least = 1e30;
    float3 most = -1e30;
    float around = 0.0;
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        if (x == 0 && y == 0) continue;
        float3 n = colour.Load(int3(clamp(p + int2(x, y), int2(0, 0), last), 0)).rgb;
        least = min(least, n);
        most = max(most, n);
        around = max(around, dot(max(n, 0.0), LUMA));
    }
    // A single bright texel counts for no more than those around it.
    float has = dot(max(c.rgb, 0.0), LUMA);
    float bound = specks * around + 0.02;
    if (specks > 0.0 && has > bound) c.rgb *= bound / has;
    least = min(least, c.rgb);
    most = max(most, c.rgb);
    float2 here = (float2(id.xy) + 0.5) * pixel;
    float2 was = here + motion.Load(int3(clamp(int2(here * vectors), int2(0, 0), int2(vectors) - 1), 0)).xy * moved;
    float share = fresh;
    if (any(was < 0.0) || any(was > 1.0)) share = 1.0;
    float3 old = before.SampleLevel(linear_clamp, was, 0).rgb;
    if (any(isnan(old)) || any(isinf(old))) share = 1.0;
    old = clamp(old, least, most);
    float4 shown = float4(share >= 1.0 ? c.rgb : lerp(old, c.rgb, share), c.a);
    output[id.xy] = shown;
    kept[id.xy] = shown;
}
"#;

/// Whether the frames before are read ([`OVER_TIME`]).
fn over_time() -> bool {
    static SET: OnceLock<bool> = OnceLock::new();
    *SET.get_or_init(|| std::env::var("VICTORY_OWN_UPSCALE").as_deref().map(str::trim) == Ok("3"))
}

/// The two textures of [`OVER_TIME`]: RGBA16F, the output's size, in
/// unordered access between upscalings; `turn` names the one written last
/// (none yet: nothing of a frame before is read).
struct Kept {
    size: [u32; 2],
    textures: [ID3D12Resource; 2],
    turn: Option<usize>,
}

// SAFETY: D3D12 device children, free-threaded.
unsafe impl Send for Kept {}

static KEPT: std::sync::Mutex<Option<Kept>> = std::sync::Mutex::new(None);

const KEPT_FORMAT: DXGI_FORMAT = DXGI_FORMAT(10);

fn keep(device: &ID3D12Device, size: [u32; 2]) -> windows::core::Result<Kept> {
    let make = || -> windows::core::Result<ID3D12Resource> {
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation; the out pointer is ours.
        unsafe {
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(size[0]),
                    Height: size[1],
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: KEPT_FORMAT,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut texture,
            )?;
        }
        texture.ok_or_else(windows::core::Error::empty)
    };
    Ok(Kept { size, textures: [make()?, make()?], turn: None })
}

/// The constants of [`OVER_TIME`] after the eight of [`constants`]: a
/// motion vector times `motion_scale` is in render pixels (FidelityFX),
/// from where a thing is to where it was.
fn constants_over_time(camera: &crate::streamline::plan::Camera, render: [u32; 2], vectors: [u32; 2], output: [u32; 2], fresh: f32) -> [f32; 8] {
    [
        camera.motion_scale[0] / render[0].max(1) as f32,
        camera.motion_scale[1] / render[1].max(1) as f32,
        vectors[0] as f32,
        vectors[1] as f32,
        1.0 / output[0].max(1) as f32,
        1.0 / output[1].max(1) as f32,
        fresh,
        2.0,
    ]
}

/// Formats a shader may write to as they are on any card of feature level
/// 12: RGBA32F, RGBA16F, RGBA16, RGB10A2, R11G11B10F, RGBA8.
const WRITTEN: [u32; 6] = [2, 10, 11, 24, 26, 28];

/// Formats a linear filter reads: [`WRITTEN`] and BGRA8.
const READ: [u32; 7] = [2, 10, 11, 24, 26, 28, 87];

/// Slots of [`Pass::views`]: two an upscaling, taken in turn; one is long
/// run by the time its turn comes again.
const VIEWS: u32 = 64;

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    /// [`OVER_TIME`]'s, if it is asked for and could be made.
    over_time: Option<(ID3D12RootSignature, ID3D12PipelineState)>,
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
}

// SAFETY: D3D12 device children, free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let made = make();
        if let Err(e) = &made {
            tracing::warn!(error = %e, "our own upscaling could not be made: the title's own runs");
        }
        made.ok()
    })
    .as_ref()
}

/// [`SHADER`] compiled, the root signature inside; else the compiler's
/// messages.
fn compile(source: &str) -> Result<windows::Win32::Graphics::Direct3D::ID3DBlob, String> {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::ID3DBlob;
    let mut code: Option<ID3DBlob> = None;
    let mut said: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointers
    // are ours.
    let done = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            windows::core::s!("own upscale"),
            None,
            None,
            windows::core::s!("main"),
            windows::core::s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut said),
        )
    };
    match (done, code) {
        (Ok(()), Some(code)) => Ok(code),
        (done, _) => {
            // SAFETY: the blob's own bytes.
            let text = said.map_or_else(String::new, |b| unsafe {
                String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize())).into_owned()
            });
            Err(format!("{:?}: {}", done.err(), text.trim_end_matches('\0').trim()))
        }
    }
}

fn make() -> windows::core::Result<Pass> {
    let host = crate::host::host().ok_or_else(windows::core::Error::empty)?;
    let code = compile(SHADER).map_err(|said| {
        tracing::warn!(said, "our own upscaling: its shader does not compile");
        windows::core::Error::empty()
    })?;
    let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    // SAFETY: the blob's own bytes (the root signature is inside the
    // shader); plain creations and queries.
    unsafe {
        let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, bytes)?;
        let pipeline: ID3D12PipelineState = host.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
            ..Default::default()
        })?;
        let over_time = if over_time() {
            let made = (|| -> windows::core::Result<_> {
                let code = compile(OVER_TIME).map_err(|said| {
                    tracing::warn!(said, "our own upscaling over time: its shader does not compile");
                    windows::core::Error::empty()
                })?;
                let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
                let root: ID3D12RootSignature = host.device.CreateRootSignature(0, bytes)?;
                let pipeline: ID3D12PipelineState = host.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                    ..Default::default()
                })?;
                Ok((root, pipeline))
            })();
            if let Err(e) = &made {
                tracing::warn!(error = %e, "our own upscaling over time could not be made: one frame alone is read");
            }
            made.ok()
        } else {
            None
        };
        let views: ID3D12DescriptorHeap = host.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: kind,
            NumDescriptors: VIEWS,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })?;
        Ok(Pass {
            cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
            gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
            step: host.device.GetDescriptorHandleIncrementSize(kind),
            over_time,
            root,
            pipeline,
            views,
        })
    }
}

/// Upscalings recorded, and those left to the title's own.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Each reason an upscaling was left to the title's own, once.
fn left(why: &'static str) -> bool {
    static SEEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    COUNTS[1].fetch_add(1, Relaxed);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&why) {
        seen.push(why);
        tracing::warn!("our own upscaling did not run, the title's own does: {why}");
    }
    false
}

/// The upscaling `up` asked for on the title's thread, done by our own
/// pass at this place of the title's list. False: nothing is recorded and
/// the title's own must run.
pub fn upscale(up: &Upscale) -> bool {
    let [colour, output] = [COLOUR, OUTPUT].map(|i| up.resources[i].0);
    if colour.is_null() || output.is_null() {
        return left("the colour or the output is missing");
    }
    if up.camera.render.contains(&0) || up.camera.output.contains(&0) {
        return left("an empty render or output size");
    }
    // Checked here, where the title's own can still run instead.
    for (resource, formats) in [(colour, &READ[..]), (output, &WRITTEN[..])] {
        if !crate::resource::is_resource(resource) {
            return left("the colour or the output is no resource of ours");
        }
        let Some(copy) = crate::resource::host_copy(resource) else {
            return left("the colour or the output has no host copy");
        };
        let (format, desc) = format_of(resource, &copy.texture);
        if !formats.contains(&format) {
            return left("the colour's or the output's format is not one the pass reads or writes");
        }
        let unordered = desc.Flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS != D3D12_RESOURCE_FLAG_NONE;
        let read = desc.Flags & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE == D3D12_RESOURCE_FLAG_NONE;
        let ok = if resource == output { unordered } else { read };
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count > 1 || !ok {
            return left("the colour or the output is not a plain 2D texture a shader reads or writes");
        }
    }
    if pass().is_none() {
        return left("the pass could not be made");
    }
    let up = *up;
    // What the work finds is known when the list is translated, after the
    // title's dispatch returned: an upscaling it cannot do leaves the
    // output as it was (the frame before).
    let asked = crate::list::external(
        up.list,
        Box::new(move |host| {
            let done = record(host, &up);
            if let Err(why) = done {
                left(why);
            }
            done.is_ok()
        }),
    );
    if !asked {
        return left("the title's list records nowhere (no host list)");
    }
    true
}

/// The motion vectors of `up` for [`OVER_TIME`], readable by a compute
/// shader in `host`: the texture, the format its view names and the
/// rectangle the vectors cover. `None` (one frame alone is read) if there
/// are none or they are no plain texture of two floats or more.
fn motion_of(host: &crate::host::HostList, up: &Upscale) -> Option<(ID3D12Resource, u32, [u32; 2])> {
    /// RGBA32F, RGBA16F, RG32F, RG16F.
    const VECTORS: [u32; 4] = [2, 10, 16, 34];
    let motion = up.resources[MOTION].0;
    if motion.is_null() || !crate::resource::is_resource(motion) {
        return None;
    }
    crate::external::prepare_input(host, motion)?;
    let (texture, state) = crate::external::host_texture(host, motion, 0xc0)?;
    let (format, desc) = format_of(motion, &texture);
    if state & 0x40 == 0 || !VECTORS.contains(&format) || desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.SampleDesc.Count > 1 {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!(format, "our own upscaling over time: the motion vectors are not a texture it reads; one frame alone is read"));
        return None;
    }
    let size = up.camera.motion_size();
    Some((texture, format, [size[0].min(desc.Width as u32).max(1), size[1].min(desc.Height).max(1)]))
}

/// The frames recorded over time and those of them that read nothing of
/// the frames before (the first, and each the title asks a reset for);
/// told once at the first and then every 600.
fn over_time_counted(alone: bool, vectors_format: u32, vectors_size: [u32; 2]) {
    static FRAMES: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];
    let frames = FRAMES[0].fetch_add(1, Relaxed) + 1;
    let alone = FRAMES[1].fetch_add(u64::from(alone), Relaxed) + u64::from(alone);
    if frames == 1 || frames.is_multiple_of(600) {
        tracing::info!(
            frames,
            alone,
            vectors_format,
            ?vectors_size,
            "our own upscaling over time (VICTORY_OWN_UPSCALE=3): frames recorded with the frame before read, and those of them that read this frame alone \
             (the first, and each the title asks a reset for)"
        );
    }
}

/// The format views of `resource` name: the title's where its host copy
/// is typeless, else the host copy's.
fn format_of(resource: crate::object::This, texture: &ID3D12Resource) -> (u32, D3D12_RESOURCE_DESC) {
    // SAFETY: a live texture.
    let desc = unsafe { texture.GetDesc() };
    (crate::resource::view_format(resource).unwrap_or(desc.Format.0 as u32), desc)
}

fn record(host: &crate::host::HostList, up: &Upscale) -> Result<(), &'static str> {
    let pass = pass().ok_or("the pass could not be made")?;
    let device = &crate::host::host().ok_or("no host")?.device;
    // Whatever states the title says they are in: the pass reads the one
    // as a compute shader's resource and writes the other, and the list
    // knows where it left them.
    const READ_BY_SHADERS: u32 = 0xc0;
    const READ_BY_COMPUTE: u32 = 0x40;
    const UNORDERED_ACCESS: u32 = 0x8;
    let [colour, output] = [COLOUR, OUTPUT].map(|i| up.resources[i].0);
    crate::external::prepare_input(host, colour).ok_or("the colour could not be prepared")?;
    let (from, state) = crate::external::host_texture(host, colour, READ_BY_SHADERS).ok_or("the colour has no host copy")?;
    if state & READ_BY_COMPUTE == 0 {
        return Err("the colour cannot be read by a shader");
    }
    let (to, state) = crate::external::host_texture(host, output, UNORDERED_ACCESS).ok_or("the output has no host copy")?;
    if state != UNORDERED_ACCESS {
        return Err("the output cannot be written by a shader (no unordered access)");
    }
    let (from_format, from_desc) = format_of(colour, &from);
    let (to_format, to_desc) = format_of(output, &to);
    if !READ.contains(&from_format) {
        tracing::warn!(format = from_format, "our own upscaling: the colour's format is not one it reads");
        return Err("the colour's format");
    }
    if !WRITTEN.contains(&to_format) {
        tracing::warn!(format = to_format, "our own upscaling: the output's format is not one it writes");
        return Err("the output's format");
    }
    if from_desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || to_desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || from_desc.SampleDesc.Count > 1
        || to_desc.Flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS == D3D12_RESOURCE_FLAG_NONE
    {
        return Err("the colour or the output is not a plain 2D texture a shader reads or writes");
    }
    let camera = up.camera;
    let texture = [from_desc.Width as u32, from_desc.Height];
    let render = [camera.render[0].min(texture[0]), camera.render[1].min(texture[1])];
    let size = [camera.output[0].min(to_desc.Width as u32), camera.output[1].min(to_desc.Height)];
    let mut constants = constants(render, texture, size, camera.jitter, jitter_sign()).to_vec();
    constants.push(specks());
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // Five slots a time over time, two else: only one of the two runs in
    // a process, and 60 is a multiple of both.
    let moved = pass.over_time.as_ref().and_then(|made| Some((made, motion_of(host, up)?)));
    let slot = NEXT.fetch_add(if moved.is_some() { 5 } else { 2 }, Relaxed) % 60;
    let cpu = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + i) * pass.step) as usize };
    let gpu = |i: u32| D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from((slot + i) * pass.step) };
    let list = &host.list;
    // SAFETY: an open list; slots of our heap, not in use by a list still
    // to run ([`VIEWS`]); live textures the list holds until its reset
    // (`crate::external::host_texture`), in the states asked above; the
    // pass's own objects live as long as the process.
    unsafe {
        device.CreateShaderResourceView(
            &from,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT(from_format as i32),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                },
            }),
            cpu(0),
        );
        device.CreateUnorderedAccessView(
            &to,
            None,
            Some(&D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT(to_format as i32),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
            }),
            cpu(1),
        );
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.as_ref().is_some_and(|k| k.size != size) || moved.is_none() {
            *kept = None;
        }
        if moved.is_some() && kept.is_none() {
            *kept = keep(device, size).inspect_err(|e| tracing::warn!(error = %e, "our own upscaling over time: no textures for the frames before")).ok();
        }
        if let (Some(((root, pipeline), (vectors, vectors_format, vectors_size))), Some(kept)) = (&moved, kept.as_mut()) {
            // The one written last is read, the other written; the views
            // of the colour and the output are moved to the tables' places.
            // On the first frame nothing was written yet: the other one
            // is read (weighed at nothing), never the one being written.
            let written = kept.turn.map_or(0, |turn| 1 - turn);
            let read = 1 - written;
            let fresh = if kept.turn.is_none() || camera.reset { 1.0 } else { 0.1 };
            over_time_counted(fresh >= 1.0, *vectors_format, *vectors_size);
            let plain = |texture: &ID3D12Resource, format: DXGI_FORMAT, at: u32| {
                device.CreateShaderResourceView(
                    texture,
                    Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: format,
                        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                        },
                    }),
                    cpu(at),
                );
            };
            let unordered = |texture: &ID3D12Resource, format: DXGI_FORMAT, at: u32| {
                device.CreateUnorderedAccessView(
                    texture,
                    None,
                    Some(&D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: format,
                        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
                    }),
                    cpu(at),
                );
            };
            plain(&from, DXGI_FORMAT(from_format as i32), 0);
            plain(vectors, DXGI_FORMAT(*vectors_format as i32), 1);
            plain(&kept.textures[read], KEPT_FORMAT, 2);
            unordered(&to, DXGI_FORMAT(to_format as i32), 3);
            unordered(&kept.textures[written], KEPT_FORMAT, 4);
            let mut all = constants.clone();
            all.pop();
            all.extend(constants_over_time(&camera, render, *vectors_size, size, fresh));
            host.keep(&kept.textures[0]);
            host.keep(&kept.textures[1]);
            let (unordered_access, shader_read) = (D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            list.ResourceBarrier(&[crate::host::transition(&kept.textures[read], unordered_access, shader_read)]);
            list.SetComputeRootSignature(root);
            list.SetPipelineState(pipeline);
            list.SetComputeRoot32BitConstants(0, 16, all.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, gpu(0));
            list.SetComputeRootDescriptorTable(2, gpu(3));
            list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
            list.ResourceBarrier(&[crate::host::transition(&kept.textures[read], shader_read, unordered_access)]);
            kept.turn = Some(written);
        } else {
            list.SetComputeRootSignature(&pass.root);
            list.SetPipelineState(&pass.pipeline);
            list.SetComputeRoot32BitConstants(0, 9, constants.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, gpu(0));
            list.SetComputeRootDescriptorTable(2, gpu(1));
            list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        }
    }
    crate::external::output_written(output);
    if COUNTS[0].fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            ?render,
            ?texture,
            output = ?size,
            colour_format = from_format,
            output_format = to_format,
            jitter = ?camera.jitter,
            jitter_counted = jitter_sign(),
            over_time = moved.is_some(),
            "our own upscaling recorded in place of the title's FidelityFX (VICTORY_OWN_UPSCALE=1 or VICTORY_FSR_SMALL_SCENE=3): a linear filter; over_time tells whether \
             the frame before is read as well (VICTORY_OWN_UPSCALE=3)"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No device: the compiler alone.
    #[test]
    fn the_shader_compiles() {
        for source in [SHADER, OVER_TIME] {
            let code = compile(source).unwrap_or_else(|said| panic!("{said}"));
            // SAFETY: a plain query.
            assert!(unsafe { code.GetBufferSize() } > 0);
        }
    }

    #[test]
    fn a_motion_vector_becomes_a_share_of_the_picture() {
        let camera = crate::streamline::plan::Camera {
            jitter: [0.0; 2],
            motion_scale: [960.0, 540.0],
            render: [960, 540],
            output: [1920, 1080],
            near: 0.1,
            far: 100.0,
            fov_y: 1.0,
            reset: false,
            flags: 0,
        };
        let c = constants_over_time(&camera, [960, 540], [960, 540], [1920, 1080], 0.1);
        assert_eq!(c, [1.0, 1.0, 960.0, 540.0, 1.0 / 1920.0, 1.0 / 1080.0, 0.1, 2.0]);
        let camera = crate::streamline::plan::Camera { motion_scale: [1.0, -1.0], ..camera };
        assert_eq!(constants_over_time(&camera, [960, 540], [960, 540], [1920, 1080], 1.0)[..2], [1.0 / 960.0, -1.0 / 540.0]);
    }

    #[test]
    fn the_constants_put_output_pixels_on_the_scene() {
        let c = constants([960, 540], [1280, 720], [1920, 1080], [0.25, -0.5], 1.0);
        assert_eq!(c, [960.0, 540.0, 1.0 / 1280.0, 1.0 / 720.0, 0.25, -0.5, 0.5, 0.5]);
        // The centre of output pixel (1919, 1079) is the scene's last half
        // texel.
        assert_eq!((1919.0 + 0.5) * c[6], 959.75);
        let c = constants([960, 540], [960, 540], [1920, 1080], [0.25, -0.5], -1.0);
        assert_eq!((c[4], c[5]), (-0.25, 0.5));
        assert_eq!(constants([1, 1], [0, 0], [0, 0], [0.0; 2], 0.0)[2..], [1.0, 1.0, 0.0, 0.0, 1.0, 1.0]);
    }
}
