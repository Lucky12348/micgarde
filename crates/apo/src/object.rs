//! Objet COM de l'APO, écrit à la main pour supporter l'**agrégation** (exigée par audiodg).
//!
//! Règles COM appliquées :
//! - l'IUnknown « non délégant » (champ `unknown`) gère le compteur de références de l'objet ;
//! - les autres interfaces délèguent QueryInterface/AddRef/Release à l'objet extérieur
//!   (`outer`), qui est l'objet lui-même quand il n'y a pas d'agrégation ;
//! - en agrégation, la création ne peut demander que IID_IUnknown.
//!
//! Chaque point d'entrée est protégé par catch_unwind : une panique ne doit jamais remonter
//! dans audiodg (elle couperait tout le son de Windows).

use std::ffi::c_void;
use std::mem::offset_of;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::{Interface, GUID, HRESULT};
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_FAIL, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, S_OK};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::CoTaskMemAlloc;
use windows_core::{IUnknown, IUnknown_Vtbl};

use crate::processor::Processor;

#[repr(C)]
struct ApoObject {
    unknown: *const IUnknown_Vtbl,
    apo: *const IAudioProcessingObject_Vtbl,
    rt: *const IAudioProcessingObjectRT_Vtbl,
    config: *const IAudioProcessingObjectConfiguration_Vtbl,
    effects: *const IAudioSystemEffects_Vtbl,
    refs: AtomicU32,
    outer: *mut c_void,
    processor: Processor,
}

// ---------------------------------------------------------------- utilitaires

unsafe fn from_field<'a>(this: *mut c_void, offset: usize) -> &'a ApoObject {
    &*((this as *mut u8).sub(offset) as *const ApoObject)
}

fn guarded(f: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

unsafe fn outer_vtbl(outer: *mut c_void) -> &'static IUnknown_Vtbl {
    &**(outer as *mut *const IUnknown_Vtbl)
}

// ---------------------------------------------------------------- IUnknown délégant

macro_rules! delegating_unknown {
    ($field:ident) => {{
        unsafe extern "system" fn qi(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
            let o = from_field(this, offset_of!(ApoObject, $field)).outer;
            (outer_vtbl(o).QueryInterface)(o, iid, out)
        }
        unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
            let o = from_field(this, offset_of!(ApoObject, $field)).outer;
            (outer_vtbl(o).AddRef)(o)
        }
        unsafe extern "system" fn release(this: *mut c_void) -> u32 {
            let o = from_field(this, offset_of!(ApoObject, $field)).outer;
            (outer_vtbl(o).Release)(o)
        }
        IUnknown_Vtbl { QueryInterface: qi, AddRef: add_ref, Release: release }
    }};
}

// ---------------------------------------------------------------- IUnknown non délégant

unsafe extern "system" fn inner_query_interface(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    let obj = from_field(this, offset_of!(ApoObject, unknown));
    let base = obj as *const ApoObject as *mut u8;
    let iid = &*iid;
    let field = if *iid == IUnknown::IID {
        offset_of!(ApoObject, unknown)
    } else if *iid == IAudioProcessingObject::IID {
        offset_of!(ApoObject, apo)
    } else if *iid == IAudioProcessingObjectRT::IID {
        offset_of!(ApoObject, rt)
    } else if *iid == IAudioProcessingObjectConfiguration::IID {
        offset_of!(ApoObject, config)
    } else if *iid == IAudioSystemEffects::IID {
        offset_of!(ApoObject, effects)
    } else {
        *out = std::ptr::null_mut();
        return E_NOINTERFACE;
    };
    let ptr = base.add(field) as *mut c_void;
    // AddRef via l'interface renvoyée : non délégant pour IUnknown, délégant (extérieur) sinon.
    ((**(ptr as *mut *const IUnknown_Vtbl)).AddRef)(ptr);
    *out = ptr;
    S_OK
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    from_field(this, offset_of!(ApoObject, unknown)).refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    let obj = from_field(this, offset_of!(ApoObject, unknown));
    let remaining = obj.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if remaining == 0 {
        drop(Box::from_raw(obj as *const ApoObject as *mut ApoObject));
    }
    remaining
}

static UNKNOWN_VTBL: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: inner_query_interface, AddRef: inner_add_ref, Release: inner_release };

// ---------------------------------------------------------------- IAudioProcessingObject

unsafe fn apo_of<'a>(this: *mut c_void) -> &'a Processor {
    &from_field(this, offset_of!(ApoObject, apo)).processor
}

unsafe extern "system" fn apo_reset(_this: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn apo_get_latency(this: *mut c_void, latency: *mut i64) -> HRESULT {
    if latency.is_null() {
        return E_POINTER;
    }
    *latency = apo_of(this).latency();
    S_OK
}

unsafe extern "system" fn apo_get_registration_properties(_this: *mut c_void, out: *mut *mut APO_REG_PROPERTIES) -> HRESULT {
    guarded(|| {
        if out.is_null() {
            return E_POINTER;
        }
        let p = CoTaskMemAlloc(std::mem::size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
        if p.is_null() {
            return E_OUTOFMEMORY;
        }
        p.write(Processor::registration_properties());
        *out = p;
        S_OK
    })
}

unsafe extern "system" fn apo_initialize(this: *mut c_void, size: u32, _data: *const u8) -> HRESULT {
    guarded(|| apo_of(this).initialize(size))
}

unsafe fn negotiate(this: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    guarded(|| {
        if out.is_null() {
            return E_POINTER;
        }
        *out = std::ptr::null_mut();
        let requested = IAudioMediaType::from_raw_borrowed(&requested);
        let mut proposed = None;
        let hr = apo_of(this).negotiate(requested, &mut proposed);
        if let Some(p) = proposed {
            *out = p.into_raw();
        }
        hr
    })
}

unsafe extern "system" fn apo_is_input_supported(this: *mut c_void, _opposite: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    negotiate(this, requested, out)
}

unsafe extern "system" fn apo_is_output_supported(this: *mut c_void, _opposite: *mut c_void, requested: *mut c_void, out: *mut *mut c_void) -> HRESULT {
    negotiate(this, requested, out)
}

unsafe extern "system" fn apo_get_input_channel_count(this: *mut c_void, count: *mut u32) -> HRESULT {
    if count.is_null() {
        return E_POINTER;
    }
    *count = apo_of(this).input_channels();
    S_OK
}

static APO_VTBL: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: delegating_unknown!(apo),
    Reset: apo_reset,
    GetLatency: apo_get_latency,
    GetRegistrationProperties: apo_get_registration_properties,
    Initialize: apo_initialize,
    IsInputFormatSupported: apo_is_input_supported,
    IsOutputFormatSupported: apo_is_output_supported,
    GetInputChannelCount: apo_get_input_channel_count,
};

// ---------------------------------------------------------------- IAudioProcessingObjectRT

unsafe extern "system" fn rt_process(
    this: *mut c_void,
    num_inputs: u32,
    inputs: *const *const APO_CONNECTION_PROPERTY,
    num_outputs: u32,
    outputs: *mut *mut APO_CONNECTION_PROPERTY,
) {
    if num_inputs != 1 || num_outputs != 1 || inputs.is_null() || outputs.is_null() {
        return;
    }
    let processor = &from_field(this, offset_of!(ApoObject, rt)).processor;
    let _ = catch_unwind(AssertUnwindSafe(|| processor.process(&**inputs, &mut **outputs)));
}

unsafe extern "system" fn rt_calc_input(_this: *mut c_void, frames: u32) -> u32 {
    frames
}

unsafe extern "system" fn rt_calc_output(_this: *mut c_void, frames: u32) -> u32 {
    frames
}

static RT_VTBL: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: delegating_unknown!(rt),
    APOProcess: rt_process,
    CalcInputFrames: rt_calc_input,
    CalcOutputFrames: rt_calc_output,
};

// ---------------------------------------------------------------- IAudioProcessingObjectConfiguration

unsafe extern "system" fn cfg_lock(
    this: *mut c_void,
    num_inputs: u32,
    inputs: *const *const APO_CONNECTION_DESCRIPTOR,
    num_outputs: u32,
    outputs: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    guarded(|| {
        if (num_inputs > 0 && inputs.is_null()) || (num_outputs > 0 && outputs.is_null()) {
            return E_POINTER;
        }
        let inputs = std::slice::from_raw_parts(inputs, num_inputs as usize);
        let outputs = std::slice::from_raw_parts(outputs, num_outputs as usize);
        from_field(this, offset_of!(ApoObject, config)).processor.lock_for_process(inputs, outputs)
    })
}

unsafe extern "system" fn cfg_unlock(this: *mut c_void) -> HRESULT {
    guarded(|| from_field(this, offset_of!(ApoObject, config)).processor.unlock_for_process())
}

static CONFIG_VTBL: IAudioProcessingObjectConfiguration_Vtbl = IAudioProcessingObjectConfiguration_Vtbl {
    base__: delegating_unknown!(config),
    LockForProcess: cfg_lock,
    UnlockForProcess: cfg_unlock,
};

static EFFECTS_VTBL: IAudioSystemEffects_Vtbl = IAudioSystemEffects_Vtbl { base__: delegating_unknown!(effects) };

// ---------------------------------------------------------------- création

/// Crée l'APO. `outer` non nul = agrégation : seul IID_IUnknown peut alors être demandé et
/// l'appelant reçoit l'IUnknown non délégant.
pub unsafe fn create(outer: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    *out = std::ptr::null_mut();
    if !outer.is_null() && *iid != IUnknown::IID {
        return CLASS_E_NOAGGREGATION;
    }
    let obj = Box::into_raw(Box::new(ApoObject {
        unknown: &UNKNOWN_VTBL,
        apo: &APO_VTBL,
        rt: &RT_VTBL,
        config: &CONFIG_VTBL,
        effects: &EFFECTS_VTBL,
        refs: AtomicU32::new(1),
        outer,
        processor: Processor::default(),
    }));
    let inner = (obj as *mut u8).add(offset_of!(ApoObject, unknown)) as *mut c_void;
    if outer.is_null() {
        (*obj).outer = inner; // sans agrégation, l'objet se contrôle lui-même
    }
    // QI non délégant (+1), puis on relâche la référence de création.
    let hr = inner_query_interface(inner, iid, out);
    inner_release(inner);
    hr
}
