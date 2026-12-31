//! Sends Switch controller and touch events through Roblox's exported input ABI.
use crate::android;
use jni::{JClass, JNIEnv};
use nxrs::pad::{Buttons, Pad, StickIndex};

type Connect = extern "C" fn(*const JNIEnv, JClass, i32, i32);
type Disconnect = extern "C" fn(*const JNIEnv, JClass, i32);
type SupportedKey = extern "C" fn(*const JNIEnv, JClass, i32, i32, u8, i32);
type SupportedMotion = extern "C" fn(*const JNIEnv, JClass, i32, i32, i32, u8, i32);
type ButtonEvent = extern "C" fn(*const JNIEnv, JClass, i32, i32, i32);
type AxisEvent = extern "C" fn(*const JNIEnv, JClass, i32, i32, f32, f32, f32);
type TouchEvent = extern "C" fn(*const JNIEnv, JClass, i32, f32, f32, i32, i32, i32);

const DEVICE: i32 = 0;
const GAMEPAD_TYPE_SWITCH: i32 = 0;
const TOUCH_BEGIN: i32 = 0;
const TOUCH_MOVE: i32 = 1;
const TOUCH_END: i32 = 2;
const NATIVE_INPUT_CLASS: JClass = 1 as JClass;
const BUTTONS: [(Buttons, i32); 16] = [
    (Buttons::A, 96),
    (Buttons::B, 97),
    (Buttons::X, 99),
    (Buttons::Y, 100),
    (Buttons::UP, 19),
    (Buttons::DOWN, 20),
    (Buttons::LEFT, 21),
    (Buttons::RIGHT, 22),
    (Buttons::L, 102),
    (Buttons::R, 103),
    (Buttons::ZL, 104),
    (Buttons::ZR, 105),
    (Buttons::STICK_L, 106),
    (Buttons::STICK_R, 107),
    (Buttons::PLUS, 108),
    (Buttons::MINUS, 109),
];
const AXES: [i32; 6] = [0, 1, 11, 14, 17, 18];
const DEADZONE: f32 = 0.15;

fn address(name: &str) -> Option<u64> {
    android::export_symbol(name)
}

pub struct RobloxInput {
    env: *const JNIEnv,
    disconnect: Disconnect,
    button_event: ButtonEvent,
    axis_event: AxisEvent,
    touch_event: TouchEvent,
    previous_buttons: u64,
    previous_axes: [f32; 6],
    previous_touch: Option<(i32, i32)>,
}

impl RobloxInput {
    /// Connects the Switch pad and advertises the inputs supported by this port.
    pub fn new(env: *const JNIEnv) -> Option<Self> {
        let connect: Connect = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeGamepadConnectEventWithGamepadType",
            )? as *const u8)
        };
        let disconnect: Disconnect = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeGamepadDisconnectEvent",
            )? as *const u8)
        };
        let supported_key: SupportedKey = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeSetGamepadSupportedKeyWithGamepadType",
            )? as *const u8)
        };
        let supported_motion: SupportedMotion = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeSetGamepadSupportedMotionWithGamepadType",
            )? as *const u8)
        };
        let button_event: ButtonEvent = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeGamepadButtonEvent",
            )? as *const u8)
        };
        let axis_event: AxisEvent = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativeGamepadAxisEvent",
            )? as *const u8)
        };
        let touch_event: TouchEvent = unsafe {
            core::mem::transmute(address(
                "Java_com_roblox_engine_jni_NativeInputInterface_nativePassInput",
            )? as *const u8)
        };

        for &(_, key) in &BUTTONS {
            supported_key(env, NATIVE_INPUT_CLASS, DEVICE, key, 1, GAMEPAD_TYPE_SWITCH);
        }
        for axis in AXES {
            supported_motion(
                env,
                NATIVE_INPUT_CLASS,
                DEVICE,
                axis,
                -1,
                1,
                GAMEPAD_TYPE_SWITCH,
            );
        }
        connect(env, NATIVE_INPUT_CLASS, DEVICE, GAMEPAD_TYPE_SWITCH);
        Some(Self {
            env,
            disconnect,
            button_event,
            axis_event,
            touch_event,
            previous_buttons: 0,
            previous_axes: [0.0; 6],
            previous_touch: None,
        })
    }

    /// Lets go of everything, so nothing stays held while a native screen has the input.
    pub fn release(&mut self) {
        for &(button, key) in &BUTTONS {
            if self.previous_buttons & button.bits() != 0 {
                (self.button_event)(self.env, NATIVE_INPUT_CLASS, DEVICE, key, 0);
            }
        }
        self.previous_buttons = 0;
        for axis in AXES {
            (self.axis_event)(self.env, NATIVE_INPUT_CLASS, DEVICE, axis, 0.0, 0.0, 0.0);
        }
        self.previous_axes = [0.0; 6];
        if let Some((x, y)) = self.previous_touch.take() {
            (self.touch_event)(self.env, NATIVE_INPUT_CLASS, 0, x as f32, y as f32, TOUCH_END, 1280, 720);
        }
    }

    pub fn update(&mut self, pad: &Pad, touch: Option<(i32, i32)>) {
        let buttons = pad.buttons().bits();
        for &(button, key) in &BUTTONS {
            let mask = button.bits();
            if (buttons ^ self.previous_buttons) & mask != 0 {
                (self.button_event)(
                    self.env,
                    NATIVE_INPUT_CLASS,
                    DEVICE,
                    key,
                    i32::from(buttons & mask != 0),
                );
            }
        }
        self.previous_buttons = buttons;

        let left = pad.stick(StickIndex::Left);
        let right = pad.stick(StickIndex::Right);
        let trigger = |button: Buttons| if buttons & button.bits() != 0 { 1.0 } else { 0.0 };
        let sticks = [stick(left.x, left.y), stick(right.x, right.y)];
        let axes = [
            sticks[0][0],
            sticks[0][1],
            sticks[1][0],
            sticks[1][1],
            trigger(Buttons::ZL),
            trigger(Buttons::ZR),
        ];
        for (i, value) in axes.iter().enumerate() {
            let pair = if i < 4 { i & !1..(i & !1) + 2 } else { i..i + 1 };
            if axes[pair.clone()] == self.previous_axes[pair] {
                continue;
            }
            let [x, y] = if i < 4 { sticks[i / 2] } else { [0.0; 2] };
            let z = if i < 4 { 0.0 } else { *value };
            (self.axis_event)(self.env, NATIVE_INPUT_CLASS, DEVICE, AXES[i], x, y, z);
        }
        self.previous_axes = axes;

        match (self.previous_touch, touch) {
            (None, Some((x, y))) => (self.touch_event)(
                self.env,
                NATIVE_INPUT_CLASS,
                0,
                x as f32,
                y as f32,
                TOUCH_BEGIN,
                1280,
                720,
            ),
            (Some((px, py)), Some((x, y))) if (px, py) != (x, y) => (self.touch_event)(
                self.env,
                NATIVE_INPUT_CLASS,
                0,
                x as f32,
                y as f32,
                TOUCH_MOVE,
                1280,
                720,
            ),
            (Some((x, y)), None) => (self.touch_event)(
                self.env,
                NATIVE_INPUT_CLASS,
                0,
                x as f32,
                y as f32,
                TOUCH_END,
                1280,
                720,
            ),
            _ => {}
        }
        self.previous_touch = touch;
    }
}

impl Drop for RobloxInput {
    fn drop(&mut self) {
        (self.disconnect)(self.env, NATIVE_INPUT_CLASS, DEVICE);
    }
}

fn stick(x: i32, y: i32) -> [f32; 2] {
    let x = x as f32 / 32767.0;
    let y = y as f32 / 32767.0;
    let squared = x * x + y * y;
    if squared <= DEADZONE * DEADZONE {
        return [0.0; 2];
    }
    let length = sqrt(squared);
    let scale = (length.min(1.0) - DEADZONE) / ((1.0 - DEADZONE) * length);
    [x * scale, y * scale]
}

fn sqrt(value: f32) -> f32 {
    #[cfg(target_arch = "aarch64")]
    {
        let out: f32;
        // SAFETY: single scalar floating-point square root instruction.
        unsafe {
            core::arch::asm!("fsqrt {0:s}, {1:s}", out(vreg) out, in(vreg) value, options(pure, nomem, nostack));
        }
        out
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let mut root = value.max(1.0);
        for _ in 0..8 {
            root = 0.5 * (root + value / root);
        }
        root
    }
}
