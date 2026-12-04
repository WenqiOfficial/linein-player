use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use windows::core::{implement, Result, PCWSTR};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

#[implement(IMMNotificationClient)]
struct Listener(Arc<AtomicBool>);

#[allow(non_snake_case)]
impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        self.0.store(true, Ordering::Release);
        Ok(())
    }
}

pub struct EndpointNotifications {
    registration: Option<(IMMDeviceEnumerator, IMMNotificationClient)>,
    initialized: bool,
    changed: Arc<AtomicBool>,
}

impl Default for EndpointNotifications {
    fn default() -> Self {
        Self::new()
    }
}

impl EndpointNotifications {
    pub fn new() -> Self {
        let changed = Arc::new(AtomicBool::new(false));
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let registration = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .ok()
                .and_then(|enumerator| {
                    let listener: IMMNotificationClient = Listener(changed.clone()).into();
                    enumerator
                        .RegisterEndpointNotificationCallback(&listener)
                        .ok()?;
                    Some((enumerator, listener))
                })
        };
        Self {
            registration,
            initialized,
            changed,
        }
    }
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

impl Drop for EndpointNotifications {
    fn drop(&mut self) {
        unsafe {
            if let Some((enumerator, listener)) = self.registration.take() {
                let _ = enumerator.UnregisterEndpointNotificationCallback(&listener);
            }
            if self.initialized {
                CoUninitialize();
            }
        }
    }
}
