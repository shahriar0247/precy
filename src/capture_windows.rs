//! Windows Graphics Capture -> D3D11 NV12 conversion -> Media Foundation H.264.
//! COM and GPU objects stay on one owned worker; encoded queues are bounded.
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{Error, Interface, Result as WinResult, BOOL},
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{E_FAIL, HMODULE, LPARAM, POINT, RECT},
        Graphics::{
            Direct3D::*,
            Direct3D10::ID3D10Multithread,
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIDevice},
            Gdi::{
                EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR,
                MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
            },
        },
        Media::MediaFoundation::*,
        System::{
            Com::CoTaskMemFree,
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
            Variant::VARIANT,
            WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
                RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
            },
        },
    },
};

const LIMIT: usize = 8 * 1024 * 1024;
unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    (&mut *(data.0 as *mut Vec<HMONITOR>)).push(monitor);
    true.into()
}
fn monitors() -> Vec<(u32, HMONITOR, MONITORINFOEXW)> {
    use sha2::{Digest, Sha256};
    unsafe {
        let mut handles = Vec::<HMONITOR>::new();
        if !EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&mut handles as *mut _ as isize),
        )
        .as_bool()
        {
            return Vec::new();
        }
        handles
            .into_iter()
            .filter_map(|monitor| {
                let mut info = MONITORINFOEXW::default();
                info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                if !GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
                    return None;
                }
                let bytes: Vec<_> = info
                    .szDevice
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect();
                let digest = Sha256::digest(bytes);
                let id = u32::from_be_bytes(digest[..4].try_into().unwrap()).max(1);
                Some((id, monitor, info))
            })
            .collect()
    }
}
pub fn displays() -> Vec<serde_json::Value> {
    monitors().into_iter().map(|(id,_,info)|{
    let rect=info.monitorInfo.rcMonitor;
            serde_json::json!({"id":id,"primary":info.monitorInfo.dwFlags&1!=0,"width":rect.right-rect.left,"height":rect.bottom-rect.top,"logical_width":rect.right-rect.left,"logical_height":rect.bottom-rect.top,"x":rect.left,"y":rect.top})
}).collect()
}
pub struct Frame {
    data: Vec<u8>,
    captured: u64,
    encoded: u64,
    key: bool,
    width: u32,
    height: u32,
    display_id: u32,
}
impl Frame {
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }
    pub fn metadata(&self) -> serde_json::Value {
        serde_json::json!({"captured_us":self.captured,"encode_us":self.encoded,"keyframe":self.key,"width":self.width,"height":self.height,"display_id":self.display_id})
    }
}
#[derive(Default)]
struct State {
    hardware: Option<bool>,
    error: Option<String>,
    frames: VecDeque<Frame>,
}
pub struct Capture {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Capture {
    pub fn start(fps: u32, bitrate: u32, display: u32) -> Result<Self, String> {
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, stopping) = (state.clone(), stop.clone());
        let worker = thread::spawn(move || {
            let result = unsafe { run(fps, bitrate, display, &shared, &stopping) };
            if let Err(error) = result {
                shared.lock().unwrap().error =
                    Some(format!("Windows capture/encode failed: {error}"));
            }
        });
        Ok(Self {
            state,
            stop,
            worker: Some(worker),
        })
    }
    pub fn status(&self) -> Result<Option<bool>, String> {
        let state = self.state.lock().unwrap();
        if let Some(error) = &state.error {
            Err(error.clone())
        } else {
            Ok(state.hardware)
        }
    }
    pub fn take(&self) -> Result<Option<Frame>, String> {
        Ok(self.state.lock().unwrap().frames.pop_front())
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            RoUninitialize();
        }
    }
}
struct CaptureCleanup {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
}
impl Drop for CaptureCleanup {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
fn require<T>(value: Option<T>) -> WinResult<T> {
    value.ok_or_else(|| Error::from_hresult(E_FAIL))
}

struct Activations {
    items: *mut Option<IMFActivate>,
    count: usize,
}
impl Drop for Activations {
    fn drop(&mut self) {
        unsafe {
            if !self.items.is_null() {
                for index in 0..self.count {
                    ptr::drop_in_place(self.items.add(index));
                }
                CoTaskMemFree(Some(self.items.cast()));
            }
        }
    }
}
struct Encoder {
    transform: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    _manager: Option<IMFDXGIDeviceManager>,
    hardware: bool,
    input: u32,
    output: u32,
    needs_input: bool,
    pending: u32,
    header: Vec<u8>,
    length_size: usize,
}
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}
impl Encoder {
    unsafe fn new(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
    ) -> WinResult<Self> {
        let input = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_NV12,
        };
        let output = MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: MFVideoFormat_H264,
        };
        let mut last = Error::from_hresult(E_FAIL);
        for hardware in [true, false] {
            let flags = if hardware {
                MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER
            } else {
                MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER
            };
            let mut items = ptr::null_mut();
            let mut count = 0;
            if let Err(error) = MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                Some(&input),
                Some(&output),
                &mut items,
                &mut count,
            ) {
                last = error;
                continue;
            }
            let activations = Activations {
                items,
                count: count as usize,
            };
            for index in 0..activations.count {
                let Some(activation) = (&*items.add(index)).as_ref() else {
                    continue;
                };
                let result = activation
                    .ActivateObject::<IMFTransform>()
                    .and_then(|transform| {
                        Self::configure(transform, device, width, height, fps, bitrate, hardware)
                    });
                match result {
                    Ok(encoder) => return Ok(encoder),
                    Err(error) => last = error,
                }
            }
        }
        Err(last)
    }
    unsafe fn configure(
        transform: IMFTransform,
        device: &ID3D11Device,
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        hardware: bool,
    ) -> WinResult<Self> {
        let attributes = transform.GetAttributes()?;
        let asynchronous = attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
        if asynchronous {
            attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        }
        let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
        let manager = if hardware {
            if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
                return Err(Error::from_hresult(E_FAIL));
            }
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = require(manager)?;
            manager.ResetDevice(device, token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            Some(manager)
        } else {
            None
        };
        let mut input_id = 0;
        let mut output_id = 0;
        let mut inputs = [0];
        let mut outputs = [0];
        if transform.GetStreamIDs(&mut inputs, &mut outputs).is_ok() {
            input_id = inputs[0];
            output_id = outputs[0];
        }
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
        out.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        transform.SetOutputType(output_id, &out, 0)?;
        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, ((width as u64) << 32) | height as u64)?;
        input.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
        input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        transform.SetInputType(input_id, &input, 0)?;
        if let Ok(codec) = transform.cast::<ICodecAPI>() {
            let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
            let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps));
        }
        let events = if asynchronous {
            Some(transform.cast()?)
        } else {
            None
        };
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(Self {
            transform,
            events,
            _manager: manager,
            hardware,
            input: input_id,
            output: output_id,
            needs_input: !asynchronous,
            pending: 0,
            header: Vec::new(),
            length_size: 4,
        })
    }
    unsafe fn output(&mut self, width: u32, height: u32) -> WinResult<Option<Frame>> {
        let info = self.transform.GetOutputStreamInfo(self.output)?;
        let sample = if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0 {
            None
        } else {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(
                info.cbSize.max(1024 * 1024).min(LIMIT as u32),
            )?)?;
            Some(sample)
        };
        let mut output = MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: self.output,
            pSample: ManuallyDrop::new(sample),
            ..Default::default()
        };
        let mut flags = 0;
        let result = self
            .transform
            .ProcessOutput(0, std::slice::from_mut(&mut output), &mut flags);
        let sample = ManuallyDrop::take(&mut output.pSample);
        ManuallyDrop::drop(&mut output.pEvents);
        if let Err(error) = result {
            if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                return Ok(None);
            }
            return Err(error);
        }
        self.pending = self.pending.saturating_sub(1);
        let Some(sample) = sample else {
            return Ok(None);
        };
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut pointer = ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut pointer, None, Some(&mut length))?;
        let bytes = if length as usize <= LIMIT && !pointer.is_null() {
            Some(std::slice::from_raw_parts(pointer, length as usize).to_vec())
        } else {
            None
        };
        buffer.Unlock()?;
        let bytes = bytes.ok_or_else(|| Error::from_hresult(E_FAIL))?;
        if self.header.is_empty() {
            if let Ok(media) = self.transform.GetOutputCurrentType(self.output) {
                if let Ok(size) = media.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                    if size < 65536 {
                        let mut header = vec![0; size as usize];
                        media.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
                        let (data, size) =
                            parameter_sets(&header).map_err(|_| Error::from_hresult(E_FAIL))?;
                        self.header = data;
                        self.length_size = size;
                    }
                }
            }
        }
        let (mut data, key) =
            annex_b(&bytes, self.length_size).map_err(|_| Error::from_hresult(E_FAIL))?;
        if key && !has_nal(&data, 7) {
            let mut frame = self.header.clone();
            frame.extend_from_slice(&data);
            data = frame;
        }
        let pts = sample.GetSampleTime().unwrap_or(0);
        let mut ticks = 0;
        let mut frequency = 0;
        QueryPerformanceCounter(&mut ticks)?;
        QueryPerformanceFrequency(&mut frequency)?;
        let now = ticks as i128 * 10_000_000 / frequency as i128;
        let age = now - pts as i128;
        let (captured, encoded) = if pts > 0 && (0..100_000_000).contains(&age) {
            let age = (age / 10) as u64;
            let realtime = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_micros() as u64;
            (realtime.saturating_sub(age), age)
        } else {
            (0, 0)
        };
        Ok(Some(Frame {
            data,
            captured,
            encoded,
            key,
            width,
            height,
            display_id: 0,
        }))
    }
}

unsafe fn texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    staging: bool,
) -> WinResult<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if staging {
            0
        } else {
            D3D11_BIND_RENDER_TARGET.0 as u32
        },
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: 0,
    };
    let mut output = None;
    device.CreateTexture2D(&desc, None, Some(&mut output))?;
    require(output)
}
unsafe fn make_sample(
    surface: &ID3D11Texture2D,
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    width: u32,
    height: u32,
    hardware: bool,
    pts: i64,
    fps: u32,
) -> WinResult<IMFSample> {
    let buffer = if hardware {
        MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, surface, 0, false)?
    } else {
        let staging = texture(device, width, height, true)?;
        context.CopyResource(&staging, surface);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let size = width * height * 3 / 2;
        let buffer = MFCreateMemoryBuffer(size)?;
        let mut destination = ptr::null_mut();
        if let Err(error) = buffer.Lock(&mut destination, None, None) {
            context.Unmap(&staging, 0);
            return Err(error);
        }
        for row in 0..height * 3 / 2 {
            ptr::copy_nonoverlapping(
                (mapped.pData as *const u8).add((row * mapped.RowPitch) as usize),
                destination.add((row * width) as usize),
                width as usize,
            );
        }
        let unlocked = buffer.Unlock();
        context.Unmap(&staging, 0);
        unlocked?;
        buffer.SetCurrentLength(size)?;
        buffer
    };
    let sample = MFCreateSample()?;
    sample.AddBuffer(&buffer)?;
    sample.SetSampleTime(pts)?;
    sample.SetSampleDuration(10_000_000 / fps as i64)?;
    Ok(sample)
}

unsafe fn run(
    fps: u32,
    bitrate: u32,
    display: u32,
    state: &Mutex<State>,
    stop: &AtomicBool,
) -> WinResult<()> {
    RoInitialize(RO_INIT_MULTITHREADED)?;
    if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
        RoUninitialize();
        return Err(error);
    }
    let _runtime = Runtime;
    if !GraphicsCaptureSession::IsSupported()? {
        return Err(Error::from_hresult(E_FAIL));
    }
    let mut device = None;
    let mut context = None;
    D3D11CreateDevice(
        None,
        D3D_DRIVER_TYPE_HARDWARE,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        None,
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        Some(&mut context),
    )?;
    let device = require(device)?;
    let context = require(context)?;
    if let Ok(multithread) = context.cast::<ID3D10Multithread>() {
        let _ = multithread.SetMultithreadProtected(true);
    }
    let dxgi: IDXGIDevice = device.cast()?;
    let direct: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
    let interop: IGraphicsCaptureItemInterop =
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let monitor = if display == 0 {
        MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
    } else {
        monitors()
            .into_iter()
            .find(|(id, _, _)| *id == display)
            .map(|(_, monitor, _)| monitor)
            .ok_or_else(|| {
                Error::new(
                    E_FAIL,
                    "Selected display is no longer available. Choose another display.",
                )
            })?
    };
    let item: GraphicsCaptureItem = interop.CreateForMonitor(monitor)?;
    let monitor_id = monitors()
        .into_iter()
        .find(|(_, handle, _)| *handle == monitor)
        .map(|(id, _, _)| id)
        .ok_or_else(|| Error::new(E_FAIL, "Cannot identify the selected display"))?;
    let size = item.Size()?;
    let width = size.Width as u32 & !1;
    let height = size.Height as u32 & !1;
    if width < 16 || height < 16 || width > 8192 || height > 8192 {
        return Err(Error::from_hresult(E_FAIL));
    }
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &direct,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        size,
    )?;
    let session = pool.CreateCaptureSession(&item)?;
    let _capture_cleanup = CaptureCleanup {
        session: session.clone(),
        pool: pool.clone(),
    };
    let video_device: ID3D11VideoDevice = device.cast()?;
    let video_context: ID3D11VideoContext = context.cast()?;
    let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        },
        InputWidth: width,
        InputHeight: height,
        OutputFrameRate: DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        },
        OutputWidth: width,
        OutputHeight: height,
        Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    };
    let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
    let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
    if let Ok(colors) = video_context.cast::<ID3D11VideoContext1>() {
        colors.VideoProcessorSetStreamColorSpace1(
            &processor,
            0,
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
        );
        colors.VideoProcessorSetOutputColorSpace1(
            &processor,
            DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        );
    }
    let mut encoder = Encoder::new(&device, width, height, fps, bitrate)?;
    state.lock().unwrap().hardware = Some(encoder.hardware);
    session.StartCapture()?;
    let mut last = Instant::now() - Duration::from_secs(1);
    let mut submitted = 0u64;
    let mut last_output = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if state.lock().unwrap().frames.len() >= 3 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        if let Some(events) = encoder.events.clone() {
            while let Ok(event) = events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                let kind = event.GetType()?;
                if kind == METransformNeedInput.0 as u32 {
                    encoder.needs_input = true;
                }
                if kind == METransformHaveOutput.0 as u32 {
                    if let Some(mut frame) = encoder.output(width, height)? {
                        frame.display_id = monitor_id;
                        state.lock().unwrap().frames.push_back(frame);
                        last_output = Instant::now();
                        if state.lock().unwrap().frames.len() >= 3 {
                            break;
                        }
                    }
                }
            }
        } else {
            while let Some(mut frame) = encoder.output(width, height)? {
                frame.display_id = monitor_id;
                state.lock().unwrap().frames.push_back(frame);
                last_output = Instant::now();
                if state.lock().unwrap().frames.len() >= 3 {
                    break;
                }
            }
        }
        if !encoder.needs_input || encoder.pending >= 4 {
            if encoder.pending > 0 && last_output.elapsed() > Duration::from_secs(2) {
                return Err(Error::new(
                    E_FAIL,
                    "The video encoder stopped producing frames. Try a lower frame rate.",
                ));
            }
            thread::sleep(Duration::from_millis(1));
            continue;
        }
        let Ok(frame) = pool.TryGetNextFrame() else {
            thread::sleep(Duration::from_millis(1));
            continue;
        };
        if last.elapsed() < Duration::from_secs_f64(1.0 / fps as f64) {
            frame.Close()?;
            continue;
        }
        let actual = frame.ContentSize()?;
        if actual.Width != size.Width || actual.Height != size.Height {
            return Err(Error::new(
                E_FAIL,
                "Display configuration changed. Reconnecting at the new resolution.",
            ));
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        let input: ID3D11Texture2D = access.GetInterface()?;
        let output = texture(&device, width, height, false)?;
        let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let output_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut input_view = None;
        let mut output_view = None;
        video_device.CreateVideoProcessorInputView(
            &input,
            &enumerator,
            &input_desc,
            Some(&mut input_view),
        )?;
        video_device.CreateVideoProcessorOutputView(
            &output,
            &enumerator,
            &output_desc,
            Some(&mut output_view),
        )?;
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(input_view),
            ..Default::default()
        };
        let converted = video_context.VideoProcessorBlt(
            &processor,
            &require(output_view)?,
            0,
            std::slice::from_ref(&stream),
        );
        ManuallyDrop::drop(&mut stream.pInputSurface);
        converted?;
        let sample = make_sample(
            &output,
            &device,
            &context,
            width,
            height,
            encoder.hardware,
            frame.SystemRelativeTime()?.Duration,
            fps,
        )?;
        if submitted == 0 {
            if let Ok(codec) = encoder.transform.cast::<ICodecAPI>() {
                let _ = codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(true));
            }
        }
        encoder.transform.ProcessInput(encoder.input, &sample, 0)?;
        encoder.pending += 1;
        if encoder.events.is_some() {
            encoder.needs_input = false;
        }
        submitted += 1;
        last = Instant::now();
        frame.Close()?;
    }
    session.Close()?;
    pool.Close()?;
    Ok(())
}

fn has_nal(bytes: &[u8], kind: u8) -> bool {
    bytes
        .windows(5)
        .any(|part| part[..4] == [0, 0, 0, 1] && part[4] & 31 == kind)
        || bytes
            .windows(4)
            .any(|part| part[..3] == [0, 0, 1] && part[3] & 31 == kind)
}
fn annex_b(bytes: &[u8], size: usize) -> Result<(Vec<u8>, bool), String> {
    if bytes.starts_with(&[0, 0, 1]) || bytes.starts_with(&[0, 0, 0, 1]) {
        return Ok((bytes.to_vec(), has_nal(bytes, 5)));
    }
    if !(1..=4).contains(&size) {
        return Err("Invalid H.264 length size".into());
    }
    let mut output = Vec::with_capacity(bytes.len() + 32);
    let mut offset = 0;
    let mut key = false;
    while offset < bytes.len() {
        if offset + size > bytes.len() {
            return Err("Truncated H.264 frame".into());
        }
        let mut length = 0usize;
        for byte in &bytes[offset..offset + size] {
            length = (length << 8) | *byte as usize;
        }
        offset += size;
        if length == 0 || length > bytes.len() - offset {
            return Err("Invalid H.264 NAL length".into());
        }
        key |= bytes[offset] & 31 == 5;
        output.extend_from_slice(&[0, 0, 0, 1]);
        output.extend_from_slice(&bytes[offset..offset + length]);
        offset += length;
    }
    Ok((output, key))
}
fn parameter_sets(bytes: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if bytes.starts_with(&[0, 0, 1]) || bytes.starts_with(&[0, 0, 0, 1]) {
        return Ok((bytes.to_vec(), 4));
    }
    if bytes.len() < 7 || bytes[0] != 1 {
        return Err("Invalid AVC configuration".into());
    }
    let size = (bytes[4] & 3) as usize + 1;
    let mut output = Vec::new();
    let mut offset = 6;
    let mut count = (bytes[5] & 31) as usize;
    for stage in 0..2 {
        if stage == 1 {
            count = *bytes.get(offset).ok_or("Missing H.264 PPS count")? as usize;
            offset += 1;
        }
        for _ in 0..count {
            if offset + 2 > bytes.len() {
                return Err("Truncated parameter set".into());
            }
            let length = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as usize;
            offset += 2;
            if length == 0 || length > bytes.len() - offset {
                return Err("Invalid parameter set length".into());
            }
            output.extend_from_slice(&[0, 0, 0, 1]);
            output.extend_from_slice(&bytes[offset..offset + length]);
            offset += length;
        }
    }
    Ok((output, size))
}
