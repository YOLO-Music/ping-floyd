//! Loading an insert (VST3, AU) and its saved state.

use super::Host;
use crate::insert::{Instance, TEST_BUNDLE, TestInstance, Vst3};
use crate::wire::InsertSpec;
use pf_plugins::{ClassId, Module, Plugin, PluginState};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// A slot's saved state, as the plug-in gives it.
pub(super) fn state_of(insert: &InsertSpec) -> Option<PluginState> {
    match insert {
        InsertSpec::Vst3 {
            component, controller, ..
        } => Some(PluginState {
            component: component.clone(),
            controller: controller.clone(),
        }),
        InsertSpec::Au { state, .. } => Some(PluginState {
            component: state.clone(),
            controller: Vec::new(),
        }),
        InsertSpec::TestAbort => None,
    }
}

/// Keeps `state` in a slot's spec (the app's `Client` does the same with the `State` event).
pub(crate) fn set_state(insert: &mut InsertSpec, state: &PluginState) {
    match insert {
        InsertSpec::Vst3 {
            component, controller, ..
        } => {
            component.clone_from(&state.component);
            controller.clone_from(&state.controller);
        }
        InsertSpec::Au { state: s, .. } => s.clone_from(&state.component),
        InsertSpec::TestAbort => {}
    }
}

/// Makes an insert (on the main thread); `test_inserts`: the test-only ones too.
pub(crate) fn load(insert: &InsertSpec, test_inserts: bool) -> Result<Box<dyn Instance>, String> {
    let test = |class: &str, component: &[u8]| -> Result<Box<dyn Instance>, String> {
        if !test_inserts {
            return Err("test inserts are off".into());
        }
        Ok(Box::new(TestInstance::load(class, component)?))
    };
    match insert {
        InsertSpec::TestAbort => test("abort", &[]),
        InsertSpec::Vst3 {
            bundle,
            class,
            component,
            ..
        } if bundle.as_os_str() == TEST_BUNDLE => test(class, component),
        InsertSpec::Vst3 {
            bundle,
            class,
            component,
            controller,
            ..
        } => load_vst3(bundle, class, component, controller),
        InsertSpec::Au {
            component_type,
            sub_type,
            manufacturer,
            state,
        } => load_au(*component_type, *sub_type, *manufacturer, state),
    }
}

fn load_vst3(bundle: &Path, class: &str, component: &[u8], controller: &[u8]) -> Result<Box<dyn Instance>, String> {
    let class = ClassId::from_hex(class).ok_or("a class id is 32 hex digits")?;
    let module = Rc::new(Module::load(bundle).map_err(|e| e.to_string())?);
    let mut plugin = Plugin::new(module, class).map_err(|e| e.to_string())?;
    if !component.is_empty() {
        let state = PluginState {
            component: component.to_vec(),
            controller: controller.to_vec(),
        };
        plugin.set_state(&state).map_err(|e| e.to_string())?;
    }
    Ok(Box::new(Vst3(plugin, Arc::default(), None)))
}

#[cfg(target_os = "macos")]
fn load_au(kind: u32, sub: u32, maker: u32, state: &[u8]) -> Result<Box<dyn Instance>, String> {
    use pf_plugins::mac::{AuId, AuPlugin};
    let mut plugin = AuPlugin::new(AuId { kind, sub, maker }).map_err(|e| e.to_string())?;
    if !state.is_empty() {
        let state = PluginState {
            component: state.to_vec(),
            controller: Vec::new(),
        };
        plugin.set_state(&state).map_err(|e| e.to_string())?;
    }
    Ok(Box::new(crate::insert::Au(plugin, Arc::default())))
}

#[cfg(not(target_os = "macos"))]
fn load_au(_: u32, _: u32, _: u32, _: &[u8]) -> Result<Box<dyn Instance>, String> {
    Err("Audio Units are Mac only".into())
}

impl Host {
    pub(super) fn load(&self, insert: &InsertSpec) -> Result<Box<dyn Instance>, String> {
        load(insert, self.test_inserts)
    }
}
