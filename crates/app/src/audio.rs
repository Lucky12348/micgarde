//! Pilotage des micros via Core Audio : liste, coupure, notifications.
//! Toute erreur matérielle (micro débranché, pilote réinitialisé) détache le micro au lieu de
//! planter ; le contrôleur le rattache ensuite. Les notifications arrivent sur des threads COM
//! et sont transmises par `sink`, qui doit seulement les poster vers le thread UI.

use windows::core::{implement, Result, GUID, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl, IAudioMeterInformation};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

use crate::settings::log;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug)]
pub enum AudioEvent {
    MuteChanged,
    DevicesChanged,
}

type Sink = fn(AudioEvent);

#[implement(IMMNotificationClient)]
struct Notifier(Sink);

impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
        (self.0)(AudioEvent::DevicesChanged);
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        (self.0)(AudioEvent::DevicesChanged);
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        (self.0)(AudioEvent::DevicesChanged);
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &windows::Win32::Foundation::PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatcher(Sink);

impl IAudioEndpointVolumeCallback_Impl for VolumeWatcher_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        (self.0)(AudioEvent::MuteChanged);
        Ok(())
    }
}

pub struct Audio {
    enumerator: IMMDeviceEnumerator,
    notifier: IMMNotificationClient,
    watcher: IAudioEndpointVolumeCallback,
    volume: Option<IAudioEndpointVolume>,
    /// Crête du micro mesurée par Windows (n'avance que si une appli écoute le micro).
    meter: Option<IAudioMeterInformation>,
    /// Dernière erreur de connexion journalisée (évite de répéter le même message).
    last_error: Option<String>,
    context: GUID,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
}

fn friendly_name(device: &IMMDevice) -> String {
    // SAFETY: appels COM sur un périphérique valide ; la chaîne allouée est libérée.
    unsafe {
        let result = (|| -> Result<String> {
            let store = device.OpenPropertyStore(STGM_READ)?;
            let value = store.GetValue(&PKEY_Device_FriendlyName)?;
            let text = PropVariantToStringAlloc(&value)?;
            let name = text.to_string().unwrap_or_default();
            CoTaskMemFree(Some(text.0 as *const _));
            Ok(name)
        })();
        result.unwrap_or_else(|_| "Micro".into())
    }
}

fn device_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: chaîne COM libérée après copie.
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0 as *const _));
        Ok(id)
    }
}

impl Audio {
    pub fn new(sink: Sink) -> Result<Audio> {
        // SAFETY: COM initialisé par l'appelant sur ce thread.
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let notifier: IMMNotificationClient = Notifier(sink).into();
            enumerator.RegisterEndpointNotificationCallback(&notifier)?;
            Ok(Audio {
                enumerator,
                notifier,
                watcher: VolumeWatcher(sink).into(),
                volume: None,
                meter: None,
                last_error: None,
                context: GUID::new().unwrap_or_default(),
                device_id: None,
                device_name: None,
            })
        }
    }

    pub fn list(&self, flow: EDataFlow) -> Vec<Device> {
        // SAFETY: énumération COM ; chaque périphérique est libéré à la fin de l'itération.
        unsafe {
            let Ok(collection) = self.enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return Vec::new() };
            let count = collection.GetCount().unwrap_or(0);
            (0..count)
                .filter_map(|i| collection.Item(i).ok())
                .filter_map(|d| Some(Device { id: device_id(&d).ok()?, name: friendly_name(&d) }))
                .collect()
        }
    }

    pub fn default_capture_id(&self) -> Option<String> {
        // SAFETY: appel COM simple.
        unsafe { self.enumerator.GetDefaultAudioEndpoint(eCapture, eConsole).ok().and_then(|d| device_id(&d).ok()) }
    }

    pub fn is_attached(&self) -> bool {
        self.volume.is_some()
    }

    pub fn attach(&mut self, id: &str) -> bool {
        self.detach();
        // SAFETY: appels COM ; en cas d'échec on reste détaché.
        let result = unsafe {
            (|| -> std::result::Result<(IAudioEndpointVolume, Option<IAudioMeterInformation>, String), String> {
                let device = self.enumerator.GetDevice(&windows::core::HSTRING::from(id)).map_err(|_| "micro absent de Windows".to_string())?;
                let state = device.GetState().map_err(|e| e.message())?;
                if state != DEVICE_STATE_ACTIVE {
                    let why = match state {
                        DEVICE_STATE_DISABLED => "désactivé dans Windows",
                        DEVICE_STATE_UNPLUGGED => "débranché",
                        _ => "indisponible",
                    };
                    return Err(format!("« {} » {why}", friendly_name(&device)));
                }
                let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).map_err(|e| e.message())?;
                volume.RegisterControlChangeNotify(&self.watcher).map_err(|e| e.message())?;
                let meter = device.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None).ok();
                Ok((volume, meter, friendly_name(&device)))
            })()
        };
        match result {
            Ok((volume, meter, name)) => {
                if self.last_error.take().is_some() {
                    log(&format!("Micro de nouveau disponible : {name}"));
                }
                self.volume = Some(volume);
                self.meter = meter;
                self.device_id = Some(id.to_string());
                self.device_name = Some(name);
                true
            }
            Err(e) => {
                // Un micro débranché est retenté chaque seconde : on ne journalise que les changements.
                if self.last_error.as_deref() != Some(e.as_str()) {
                    log(&format!("Micro indisponible : {e}"));
                    self.last_error = Some(e);
                }
                false
            }
        }
    }

    /// Crête actuelle du micro (0…1), 0 si indisponible.
    pub fn peak(&self) -> f32 {
        // SAFETY: appel COM simple.
        self.meter.as_ref().and_then(|m| unsafe { m.GetPeakValue() }.ok()).unwrap_or(0.0)
    }

    pub fn detach(&mut self) {
        self.meter = None;
        if let Some(volume) = self.volume.take() {
            // SAFETY: désinscription du rappel enregistré dans attach().
            unsafe {
                let _ = volume.UnregisterControlChangeNotify(&self.watcher);
            }
        }
        self.device_id = None;
        self.device_name = None;
    }

    pub fn is_device_active(&self) -> bool {
        let Some(id) = &self.device_id else { return false };
        // SAFETY: appel COM simple.
        unsafe {
            self.enumerator
                .GetDevice(&windows::core::HSTRING::from(id.as_str()))
                .and_then(|d| d.GetState())
                .map(|s| s == DEVICE_STATE_ACTIVE)
                .unwrap_or(false)
        }
    }

    /// None : aucun micro utilisable.
    pub fn muted(&mut self) -> Option<bool> {
        let volume = self.volume.as_ref()?;
        // SAFETY: appel COM simple.
        match unsafe { volume.GetMute() } {
            Ok(m) => Some(m.as_bool()),
            Err(_) => {
                self.detach();
                None
            }
        }
    }

    pub fn set_muted(&mut self, muted: bool) -> bool {
        let Some(volume) = self.volume.as_ref() else { return false };
        // SAFETY: appel COM simple.
        match unsafe { volume.SetMute(muted, &self.context) } {
            Ok(()) => true,
            Err(e) => {
                log(&format!("Changement d'état du micro impossible : {}", e.message()));
                self.detach();
                false
            }
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.detach();
        // SAFETY: désinscription du rappel enregistré dans new().
        unsafe {
            let _ = self.enumerator.UnregisterEndpointNotificationCallback(&self.notifier);
        }
    }
}
