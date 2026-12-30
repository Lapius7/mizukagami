use std::mem::ManuallyDrop;
use windows::core::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(windows::Win32::Foundation::HANDLE);
impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        unsafe { SetEvent(self.0) }
    }
}

/// 指定したプロセスが鳴らしている音だけを取り込む。Discord の「アプリを共有」と同じ仕組み。
pub fn run(pid: u32, secs: f64, out: Option<String>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        sessions(pid);
        let ev = CreateEventW(None, false, false, None).unwrap();
        let mut p = AUDIOCLIENT_ACTIVATION_PARAMS { ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, ..Default::default() };
        p.Anonymous.ProcessLoopbackParams = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE };
        let mut v = PROPVARIANT::default();
        let i = &mut v.Anonymous.Anonymous;
        i.vt = VT_BLOB;
        i.Anonymous.blob = BLOB { cbSize: size_of_val(&p) as u32, pBlobData: &mut p as *mut _ as *mut u8 };
        let v = ManuallyDrop::new(v);
        let h: IActivateAudioInterfaceCompletionHandler = Done(ev).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*v), &h).unwrap();
        WaitForSingleObject(ev, 5000);
        let (mut hr, mut c) = (HRESULT(0), None);
        op.GetActivateResult(&mut hr, &mut c).unwrap();
        hr.ok().unwrap();
        let c: IAudioClient = c.unwrap().cast().unwrap();
        let f = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: 48000, wBitsPerSample: 32, nBlockAlign: 8, nAvgBytesPerSec: 384000, cbSize: 0 };
        c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 2_000_000, 0, &f, None).unwrap();
        c.SetEventHandle(ev).unwrap();
        let cap: IAudioCaptureClient = c.GetService().unwrap();
        c.Start().unwrap();
        let t = std::time::Instant::now();
        let mut all: Vec<f32> = vec![];
        while t.elapsed().as_secs_f64() < secs {
            WaitForSingleObject(ev, 200);
            while cap.GetNextPacketSize().unwrap_or(0) > 0 {
                let (mut d, mut n, mut fl) = (std::ptr::null_mut(), 0, 0);
                cap.GetBuffer(&mut d, &mut n, &mut fl, None, None).unwrap();
                if fl & 2 != 0 {
                    all.extend(std::iter::repeat_n(0.0, n as usize * 2));
                } else {
                    all.extend_from_slice(std::slice::from_raw_parts(d as *const f32, n as usize * 2));
                }
                let _ = cap.ReleaseBuffer(n);
            }
        }
        let _ = c.Stop();
        let peak = all.iter().fold(0f32, |a, b| a.max(b.abs()));
        println!("process loopback: {:.1} s, peak {peak:.4}", all.len() as f64 / 96000.0);
        if let Some(o) = out {
            std::fs::write(o, all.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
    }
}

/// 音量ミキサーから見えるか。相手のプロセスの分だけを数える。
unsafe fn sessions(pid: u32) {
    let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
    let all = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
    for i in 0..all.GetCount().unwrap() {
        let m: IAudioSessionManager2 = all.Item(i).unwrap().Activate(CLSCTX_ALL, None).unwrap();
        let l = m.GetSessionEnumerator().unwrap();
        for j in 0..l.GetCount().unwrap() {
            let s: IAudioSessionControl2 = l.GetSession(j).unwrap().cast().unwrap();
            if s.GetProcessId().unwrap_or(0) == pid {
                let v: ISimpleAudioVolume = s.cast().unwrap();
                println!("session: state {} muted {} volume {}", s.GetState().unwrap().0, v.GetMute().unwrap().as_bool(), v.GetMasterVolume().unwrap());
            }
        }
    }
}
