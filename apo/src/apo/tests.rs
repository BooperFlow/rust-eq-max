//! In-process tests of the COM object (Windows only), driving it the way the
//! audio engine does: class factory -> Initialize -> format negotiation ->
//! LockForProcess -> APOProcess.

use super::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;

#[implement(IAudioMediaType)]
struct MockType(UNCOMPRESSEDAUDIOFORMAT);

impl IAudioMediaType_Impl for MockType_Impl {
    fn IsCompressedFormat(&self) -> Result<BOOL> {
        Ok(false.into())
    }
    fn IsEqual(&self, _other: Option<&IAudioMediaType>) -> Result<u32> {
        Ok(0)
    }
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        std::ptr::null_mut()
    }
    fn GetUncompressedAudioFormat(&self, p: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> {
        unsafe { *p = self.0 };
        Ok(())
    }
}

fn media(float: bool, channels: u32, rate: f32) -> IAudioMediaType {
    MockType(UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: if float { IEEE_FLOAT } else { GUID::from_u128(1) },
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: if float { 4 } else { 2 },
        dwValidBitsPerSample: if float { 32 } else { 16 },
        fFramesPerSecond: rate,
        dwChannelMask: 3,
    })
    .into()
}

fn create() -> IAudioProcessingObject {
    unsafe {
        let mut f: *mut c_void = std::ptr::null_mut();
        DllGetClassObject(&CLSID, &IClassFactory::IID, &mut f).ok().unwrap();
        let factory = IClassFactory::from_raw(f);
        factory.CreateInstance::<Option<&IUnknown>, IAudioProcessingObject>(None).unwrap()
    }
}

/// Run 1 s of a 1 kHz tone at 0.1 through the APO (480-frame blocks, in
/// place) and return the peak of the last half second.
fn tone_peak(rt: &IAudioProcessingObjectRT, buf: &mut [f32], frames: u32) -> f32 {
    let mut peak = 0f32;
    for block in 0..100u32 {
        for (k, s) in buf.chunks_exact_mut(2).enumerate() {
            let t = (block * frames + k as u32) as f32 / 48000.0;
            let x = 0.1 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
            s[0] = x;
            s[1] = x;
        }
        let mut prop = APO_CONNECTION_PROPERTY {
            pBuffer: buf.as_mut_ptr() as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        let pin: *const APO_CONNECTION_PROPERTY = &prop;
        let mut pout: *mut APO_CONNECTION_PROPERTY = &mut prop;
        unsafe { rt.APOProcess(1, &pin, 1, &mut pout) };
        assert_eq!(prop.u32BufferFlags, BUFFER_VALID);
        assert_eq!(prop.u32ValidFrameCount, frames);
        if block >= 50 {
            peak = buf.iter().fold(peak, |m, s| m.max(s.abs()));
        }
    }
    peak
}

/// One test (the config dir is process-global state).
#[test]
fn processes_audio_like_the_audio_engine() {
    // Unknown class -> refused.
    unsafe {
        let mut f: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            DllGetClassObject(&GUID::from_u128(42), &IClassFactory::IID, &mut f),
            CLASS_E_CLASSNOTAVAILABLE
        );
    }

    // Config: band 1 = +12 dB peaking at 1 kHz, everything else flat.
    let dir = std::env::temp_dir().join(format!("rust-eq-max-apo-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("RUST_EQ_MAX_DIR", &dir);
    let mut cfg = Config::default();
    cfg.bands[0].freq = 1000.0;
    cfg.bands[0].gain_db = 12.0;
    cfg.bands[0].q = 1.0;
    cfg.save(&config_path()).unwrap();

    let apo = create();
    unsafe {
        let props = apo.GetRegistrationProperties().unwrap();
        assert_eq!((*props).clsid, CLSID);
        assert_eq!((*props).iidAPOInterfaceList[0], IAudioProcessingObject::IID);
        windows::Win32::System::Com::CoTaskMemFree(Some(props as *const c_void));

        apo.Initialize(&[]).unwrap();
        let fmt = media(true, 2, 48000.0);
        apo.IsInputFormatSupported(None, &fmt).unwrap();
        apo.IsOutputFormatSupported(None, &fmt).unwrap();
        assert!(apo.IsInputFormatSupported(None, &media(false, 2, 48000.0)).is_err());

        let frames = 480u32;
        let mut buf = vec![0f32; frames as usize * 2];
        let desc = APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE(0),
            pBuffer: buf.as_mut_ptr() as usize,
            u32MaxFrameCount: frames,
            pFormat: std::mem::ManuallyDrop::new(Some(fmt.clone())),
            u32Signature: 0,
        };
        let pdesc: *const APO_CONNECTION_DESCRIPTOR = &desc;
        let cfg_if: IAudioProcessingObjectConfiguration = apo.cast().unwrap();
        cfg_if.LockForProcess(&[pdesc], &[pdesc]).unwrap();
        assert_eq!(apo.GetInputChannelCount().unwrap(), 2);

        let rt: IAudioProcessingObjectRT = apo.cast().unwrap();
        // +12 dB = x3.98
        let peak = tone_peak(&rt, &mut buf, frames);
        assert!((peak - 0.398).abs() < 0.01, "peak {peak}");

        // Live config change: flat -> the tone passes unchanged.
        std::thread::sleep(Duration::from_millis(1100)); // mtime granularity
        Config::default().save(&config_path()).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let peak = tone_peak(&rt, &mut buf, frames);
        assert!((peak - 0.1).abs() < 0.003, "peak after reload {peak}");

        cfg_if.UnlockForProcess().unwrap();
        drop(std::mem::ManuallyDrop::into_inner(desc.pFormat));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
