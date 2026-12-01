//! ContextActionService's device side: the engine keeps the bindings (its services/context_actions.rs, measured in a client); this
//! layer hands it the input and draws the touch buttons (touch_buttons.rs).

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use mlua::prelude::*;

use super::{Cx, Input, touch_buttons};
use super::super::{Engine, InstanceId, services};

#[derive(Default)]
pub struct Actions {
    /// The touch buttons' Luau half (touch_buttons.rs), made by the first bind that asks for a button on a touch device
    pub(super) touch: RefCell<Option<LuaTable>>,
    /// The ContextActionGui it made
    pub(super) touch_gui: Cell<Option<InstanceId>>,
}

struct Buttons(Weak<Input>);

impl services::context_actions::TouchButtons for Buttons {
    fn bound(&self, lua: &Lua, engine: &Rc<Engine>, action: &LuaString) -> LuaResult<()> {
        match self.0.upgrade() {
            Some(input) if touch_buttons::enabled(engine) => touch_buttons::bind(lua, engine, &input, &action.to_string_lossy()),
            _ => Ok(()),
        }
    }
    fn unbound(&self, _: &Lua, _: &Rc<Engine>, action: &LuaString) -> LuaResult<()> {
        self.0.upgrade().map_or(Ok(()), |input| touch_buttons::unbind(&input, &action.to_string_lossy()))
    }
    fn cleared(&self, _: &Lua, _: &Rc<Engine>) -> LuaResult<()> {
        self.0.upgrade().map_or(Ok(()), |input| touch_buttons::clear(&input))
    }
    fn set(&self, _: &Lua, _: &Rc<Engine>, action: &LuaString, what: &'static str, value: LuaValue) -> LuaResult<()> {
        self.0.upgrade().map_or(Ok(()), |input| touch_buttons::update(&input, what, &action.to_string_lossy(), value))
    }
    fn button(&self, _: &Lua, _: &Rc<Engine>, action: &LuaString) -> LuaResult<LuaValue> {
        self.0.upgrade().map_or(Ok(LuaValue::Nil), |input| touch_buttons::button(&input, &action.to_string_lossy()))
    }
}

pub(super) fn install(engine: &Rc<Engine>, input: &Rc<Input>) {
    services::context_actions::set_touch_buttons(engine, Rc::new(Buttons(Rc::downgrade(input))));
}

/// Hands an input no GUI took (`object`, its state the input's) to the bindings, which run from the top until one sinks it
/// (the engine's services::context_actions::deliver): whether one did. The caller then gives UserInputService's event
/// gameProcessed true and fires neither the legacy Mouse's button, wheel or key event nor the InputActions'.
pub(super) fn deliver(cx: &Cx, object: InstanceId) -> LuaResult<bool> {
    services::context_actions::deliver(cx.lua, cx.engine, object)
}

/// How many MouseButton1 presses a key's press or release `object` makes: the keys ContextActionService:BindActivate bound for
/// its UserInputType that are its KeyCode (the engine's services::context_actions::activations; mod.rs bound_click makes them)
pub(super) fn activations(cx: &Cx, object: InstanceId) -> usize {
    services::context_actions::activations(cx.engine, object)
}
