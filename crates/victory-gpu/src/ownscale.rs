//! An upscaling of our own in place of the title's FidelityFX one, for a
//! scene smaller than the title's shipping FSR4 takes
//! (`VICTORY_OWN_UPSCALE=1`, or `VICTORY_FSR_SMALL_SCENE=3` with `VICTORY_FSR_PATH=1`; off by default,
//! not run): one compute pass at the place of the title's dispatch
//! (`crate::list::external`, as DLSS has it) reads the colour's render
//! rectangle with a linear filter, at the place the frame's jitter moved it
//! from, and writes the output. Nothing of the frames before is read: no
//! anti-aliasing over time, which the title's upscaler does, so edges
//! shimmer more than with it. Depth, motion vectors and the masks are not
//! read.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use crate::streamline::{COLOUR, OUTPUT, Upscale};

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
fn compile() -> Result<windows::Win32::Graphics::Direct3D::ID3DBlob, String> {
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::ID3DBlob;
    let mut code: Option<ID3DBlob> = None;
    let mut said: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointers
    // are ours.
    let done = unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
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
    let code = compile().map_err(|said| {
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
    let slot = NEXT.fetch_add(2, Relaxed) % VIEWS;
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
        list.SetComputeRootSignature(&pass.root);
        list.SetPipelineState(&pass.pipeline);
        list.SetComputeRoot32BitConstants(0, 9, constants.as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, gpu(0));
        list.SetComputeRootDescriptorTable(2, gpu(1));
        list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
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
            "our own upscaling recorded in place of the title's FidelityFX (VICTORY_OWN_UPSCALE=1 or VICTORY_FSR_SMALL_SCENE=3): a linear filter, nothing \
             over time"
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
        let code = compile().unwrap_or_else(|said| panic!("{said}"));
        // SAFETY: a plain query.
        assert!(unsafe { code.GetBufferSize() } > 0);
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
