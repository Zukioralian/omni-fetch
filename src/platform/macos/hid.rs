use super::*;

// ---------------------------------------------------------------------------
// Peripherals
// ---------------------------------------------------------------------------

pub(super) fn hid(_kind: &str, class: &CStr) -> Collected {
    let mut names = iokit_names(class);
    names.sort();
    names.dedup();
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

pub(super) fn touchpad() -> Collected {
    let names = iokit_names(c"AppleMultitouchDevice");
    if names.is_empty() {
        hid("touchpad", c"AppleUSBMultitouch")
    } else {
        display_only(names.join(", "))
    }
}

pub(super) fn camera() -> Collected {
    let mut names = iokit_names(c"AppleCameraInterface");
    names.sort();
    names.dedup();
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

pub(super) fn gamepad() -> Collected {
    hid("gamepad", c"AppleGCGamepad")
}

pub(super) fn bluetooth() -> Collected {
    let controllers = iokit_names(c"IOBluetoothHCIController");
    if controllers.is_empty() && iokit_names(c"IOBluetoothDevice").is_empty() {
        return None;
    }
    display_only("On".into())
}

pub(super) fn bluetoothradio() -> Collected {
    let names = iokit_names(c"IOBluetoothHCIController");
    if names.is_empty() {
        None
    } else {
        display_only(names.join(", "))
    }
}

pub(super) fn audioserver() -> Collected {
    display_only("CoreAudio".into())
}

pub(super) fn sound() -> Collected {
    let names = iokit_names(c"IOAudioEngine");
    if names.is_empty() {
        display_only("Apple Audio".into())
    } else {
        display_only(names.join(", "))
    }
}
