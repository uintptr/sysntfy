//! The C functions of WINGs that this program calls, as declared in `WINGs.h` and `WUtil.h`.

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

/// Declare C types that are only ever used behind a pointer. Each gets its own Rust type, so that
/// the compiler refuses a list where a button is expected.
macro_rules! opaque {
    ($($name:ident),*) => {
        $(
            #[repr(C)]
            pub struct $name {
                _private: [u8; 0],
            }
        )*
    };
}

opaque!(
    Button, Color, Display, Font, Gc, Label, List, Screen, Text, Window
);

/// `WMWidget` is `void` in C too, because it stands for any of the widgets.
pub type Widget = c_void;
/// `WMAction`: called with the widget and the pointer that was registered with it.
pub type Action = extern "C" fn(*mut Widget, *mut c_void);
/// `WMInputProc`: called with the file descriptor, the condition, and the registered pointer.
pub type InputProc = extern "C" fn(c_int, c_int, *mut c_void);
/// `WMListDrawProc`: called with the list, row, X drawable, row text, state, and row area.
pub type ListDrawProc = extern "C" fn(*mut List, c_int, c_ulong, *mut c_char, c_int, *const Rect);

/// `WMRect`: a position and a size.
#[repr(C)]
pub struct Rect {
    pub x: c_int,
    pub y: c_int,
    pub width: c_uint,
    pub height: c_uint,
}

/// `WMTitledWindowMask | WMClosableWindowMask`.
pub const TITLED_AND_CLOSABLE: c_int = 1 | 2;
/// `WBBSpringLoadedMask | WBBPushInMask | WBBPushChangeMask | WBBPushLightMask`, which is what the
/// C macro `WMCreateCommandButton` uses.
pub const COMMAND_BUTTON: c_int = 1 | 2 | 4 | 8;
/// `WIReadMask`.
pub const READABLE: c_int = 1;
/// `WLDSSelected`.
pub const SELECTED: c_int = 1 << 16;

// Debian only ships the names without a version, such as `libWINGs.so`, in `libwings-dev`.
// `+verbatim` links to the library that is there wherever Window Maker is installed.
#[link(name = "libWINGs.so.3", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    pub fn WMInitializeApplication(name: *const c_char, argc: *mut c_int, argv: *mut *mut c_char);
    pub fn WMOpenScreen(display: *const c_char) -> *mut Screen;
    pub fn WMScreenDisplay(screen: *mut Screen) -> *mut Display;
    pub fn WMScreenMainLoop(screen: *mut Screen) -> !;
    pub fn WMWidgetScreen(widget: *mut Widget) -> *mut Screen;

    pub fn WMMoveWidget(widget: *mut Widget, x: c_int, y: c_int);
    pub fn WMResizeWidget(widget: *mut Widget, width: c_uint, height: c_uint);
    pub fn WMRealizeWidget(widget: *mut Widget);
    pub fn WMMapWidget(widget: *mut Widget);
    pub fn WMMapSubwidgets(widget: *mut Widget);
    pub fn WMUnmapWidget(widget: *mut Widget);
    pub fn WMHangData(widget: *mut Widget, data: *mut c_void);
    pub fn WMGetHangedData(widget: *mut Widget) -> *mut c_void;

    pub fn WMCreateWindowWithStyle(
        screen: *mut Screen,
        name: *const c_char,
        style: c_int,
    ) -> *mut Window;
    pub fn WMSetWindowTitle(window: *mut Window, title: *const c_char);
    pub fn WMSetWindowCloseAction(window: *mut Window, action: Action, data: *mut c_void);
    pub fn WMSetWindowUserPosition(window: *mut Window, x: c_int, y: c_int);

    pub fn WMCreateCustomButton(parent: *mut Widget, behavior: c_int) -> *mut Button;
    pub fn WMSetButtonText(button: *mut Button, text: *const c_char);
    pub fn WMSetButtonAction(button: *mut Button, action: Action, data: *mut c_void);
    pub fn WMSetButtonEnabled(button: *mut Button, enabled: c_int);

    pub fn WMCreateLabel(parent: *mut Widget) -> *mut Label;
    pub fn WMSetLabelText(label: *mut Label, text: *const c_char);

    pub fn WMCreateList(parent: *mut Widget) -> *mut List;
    pub fn WMSetListAction(list: *mut List, action: Action, data: *mut c_void);
    pub fn WMSetListUserDrawProc(list: *mut List, draw: ListDrawProc);
    pub fn WMSetListUserDrawItemHeight(list: *mut List, height: u16);
    pub fn WMInsertListItem(list: *mut List, row: c_int, text: *const c_char) -> *mut c_void;
    pub fn WMClearList(list: *mut List);
    pub fn WMSelectListItem(list: *mut List, row: c_int);
    pub fn WMGetListSelectedItemRow(list: *mut List) -> c_int;
    pub fn WMGetListPosition(list: *mut List) -> c_int;
    pub fn WMSetListPosition(list: *mut List, row: c_int);

    pub fn WMCreateTextForDocumentType(
        parent: *mut Widget,
        parser: Option<Action>,
        writer: Option<Action>,
    ) -> *mut Text;
    pub fn WMSetTextEditable(text: *mut Text, editable: c_int);
    pub fn WMSetTextHasVerticalScroller(text: *mut Text, has_scroller: c_int);
    pub fn WMSetTextDefaultFont(text: *mut Text, font: *mut Font);
    pub fn WMSetTextDefaultColor(text: *mut Text, color: *mut Color);
    pub fn WMFreezeText(text: *mut Text);
    pub fn WMThawText(text: *mut Text);
    pub fn WMAppendTextStream(text: *mut Text, content: *const c_char);

    pub fn WMSystemFontOfSize(screen: *mut Screen, size: c_int) -> *mut Font;
    pub fn WMBoldSystemFontOfSize(screen: *mut Screen, size: c_int) -> *mut Font;
    pub fn WMFontHeight(font: *mut Font) -> c_uint;
    pub fn WMWidthOfString(font: *mut Font, text: *const c_char, length: c_int) -> c_int;
    pub fn WMDrawString(
        screen: *mut Screen,
        drawable: c_ulong,
        color: *mut Color,
        font: *mut Font,
        x: c_int,
        y: c_int,
        text: *const c_char,
        length: c_int,
    );
    pub fn WMBlackColor(screen: *mut Screen) -> *mut Color;
    pub fn WMDarkGrayColor(screen: *mut Screen) -> *mut Color;
    pub fn WMGrayColor(screen: *mut Screen) -> *mut Color;
    pub fn WMWhiteColor(screen: *mut Screen) -> *mut Color;
    pub fn WMCreateNamedColor(screen: *mut Screen, name: *const c_char, exact: c_int)
    -> *mut Color;
    pub fn WMColorGC(color: *mut Color) -> *mut Gc;
}

#[link(name = "libWUtil.so.5", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    pub fn WMAddInputHandler(
        descriptor: c_int,
        condition: c_int,
        handler: InputProc,
        data: *mut c_void,
    ) -> *mut c_void;
}

#[link(name = "libX11.so.6", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    pub fn XFillRectangle(
        display: *mut Display,
        drawable: c_ulong,
        context: *mut Gc,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
    ) -> c_int;
    pub fn XFillArc(
        display: *mut Display,
        drawable: c_ulong,
        context: *mut Gc,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
        start: c_int,
        extent: c_int,
    ) -> c_int;
}
