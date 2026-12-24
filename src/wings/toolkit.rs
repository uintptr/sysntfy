//! A small safe layer over WINGs.
//!
//! Everything created here lives until the program ends, so nothing is ever freed: the program has
//! one window, which it only hides. The types hold raw pointers, which makes the compiler keep them
//! on the thread that created them. WINGs requires that, because it does not use locks.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void},
    os::fd::{IntoRawFd, OwnedFd},
    ptr,
};

use super::ffi;

const TEXT_SIZE: c_int = 13;
const TITLE_SIZE: c_int = 15;
/// Height of a list row, in pixels.
pub const ROW_HEIGHT: u16 = 20;
/// Left edges of the columns of a list row: topic, then title.
const COLUMNS: [c_int; 2] = [18, 90];
/// Space at the right edge of a list row, and between the title and the age.
const ROW_MARGIN: c_int = 6;
const MARK_SIZE: c_uint = 7;
/// X11 measures angles in 64ths of a degree.
const FULL_CIRCLE: c_int = 360 * 64;
/// Separates the columns in the text of a list row.
const SEPARATOR: char = '\t';

/// Position and size of a widget in its window: x, y, width, and height.
pub type Place = (i32, i32, u32, u32);

/// What the mark in front of a list row says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Nothing: the message was read.
    Read,
    /// A black dot, and bold text.
    Unread,
    /// A red dot, and bold text.
    Urgent,
}

/// Fonts and colors, which WINGs creates once per screen.
#[derive(Clone, Copy)]
struct Style {
    regular: *mut ffi::Font,
    bold: *mut ffi::Font,
    title: *mut ffi::Font,
    black: *mut ffi::Color,
    dark_gray: *mut ffi::Color,
    gray: *mut ffi::Color,
    white: *mut ffi::Color,
    red: *mut ffi::Color,
}

/// Convert text for C, which ends a string at the first zero byte.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// Give C a pointer to a closure that is never freed.
///
/// A `Box<dyn Fn()>` is two pointers wide, and C only stores one, hence the box around it.
fn leak(run: impl Fn() + 'static) -> *mut c_void {
    let run: Box<dyn Fn()> = Box::new(run);
    Box::into_raw(Box::new(run)).cast()
}

/// Call a closure from [`leak`].
fn call(data: *mut c_void) {
    // SAFETY: every registration in this module passes a pointer from `leak`, which stays valid.
    let run = unsafe { &*data.cast::<Box<dyn Fn()>>() };
    run();
}

extern "C" fn on_action(_widget: *mut ffi::Widget, data: *mut c_void) {
    call(data);
}

extern "C" fn wake(_descriptor: c_int, _condition: c_int, data: *mut c_void) {
    call(data);
}

/// Draw one row: a mark, the topic, the title, and the age on the right.
extern "C" fn draw_row(
    list: *mut ffi::List,
    _row: c_int,
    drawable: c_ulong,
    text: *mut c_char,
    state: c_int,
    area: *const ffi::Rect,
) {
    // SAFETY: WINGs passes a valid list, area, and zero-terminated text. `Screen::list` has hung a
    // `Style` on the list before it could be drawn, and its fonts and colors are never freed.
    unsafe {
        let style = &*ffi::WMGetHangedData(list.cast()).cast::<Style>();
        let area = &*area;
        let screen = ffi::WMWidgetScreen(list.cast());
        let display = ffi::WMScreenDisplay(screen);
        let text = CStr::from_ptr(text).to_string_lossy();
        let mut columns = text.split(SEPARATOR);
        let mut column = || columns.next().unwrap_or_default();
        let (mark, topic, age, title) = (column(), column(), column(), column());

        let selected = state & ffi::SELECTED != 0;
        let back = if selected { style.white } else { style.gray };
        let fill = |x, width| {
            ffi::XFillRectangle(
                display,
                drawable,
                ffi::WMColorGC(back),
                x,
                0,
                width,
                area.height,
            );
        };
        let font = if mark.is_empty() {
            style.regular
        } else {
            style.bold
        };
        let height = area.height.cast_signed();
        let top = height.saturating_sub(ffi::WMFontHeight(font).cast_signed()) / 2;
        let draw = |x, text: &str| {
            let text = c_string(text);
            let length = c_int::try_from(text.count_bytes()).unwrap_or(c_int::MAX);
            ffi::WMDrawString(
                screen,
                drawable,
                style.black,
                font,
                x,
                top,
                text.as_ptr(),
                length,
            );
        };

        let [topic_left, title_left] = COLUMNS;
        let width = area.width.cast_signed();
        let age_text = c_string(age);
        let age_length = c_int::try_from(age_text.count_bytes()).unwrap_or(c_int::MAX);
        let age_width = ffi::WMWidthOfString(font, age_text.as_ptr(), age_length);
        let age_left = width.saturating_sub(ROW_MARGIN).saturating_sub(age_width);

        // WINGs does not cut text short, so each column covers the end of the one before it.
        fill(0, area.width);
        draw(topic_left, topic);
        fill(title_left.saturating_sub(ROW_MARGIN), area.width);
        draw(title_left, title);
        fill(age_left.saturating_sub(ROW_MARGIN), area.width);
        draw(age_left, age);
        if !mark.is_empty() {
            let color = if mark == "!" { style.red } else { style.black };
            let mark_side = MARK_SIZE.cast_signed();
            ffi::XFillArc(
                display,
                drawable,
                ffi::WMColorGC(color),
                topic_left.saturating_sub(mark_side) / 2,
                height.saturating_sub(mark_side) / 2,
                MARK_SIZE,
                MARK_SIZE,
                0,
                FULL_CIRCLE,
            );
        }
    }
}

/// Call a closure whenever a file descriptor has something to read, while [`Screen::run`] runs.
pub fn on_readable(descriptor: OwnedFd, run: impl Fn() + 'static) {
    // SAFETY: the descriptor stays open, because `into_raw_fd` gives up closing it.
    unsafe {
        ffi::WMAddInputHandler(descriptor.into_raw_fd(), ffi::READABLE, wake, leak(run));
    }
}

/// Move a new widget to its place in its window.
fn put<T>(widget: *mut T, (x, y, width, height): Place) {
    // SAFETY: only called below, with widgets that were just created.
    unsafe {
        ffi::WMMoveWidget(widget.cast(), x, y);
        ffi::WMResizeWidget(widget.cast(), width, height);
    }
}

/// The connection of WINGs to the X server.
#[derive(Clone, Copy)]
pub struct Screen {
    raw: *mut ffi::Screen,
    style: Style,
}

impl Screen {
    /// Start WINGs and connect to the X server.
    ///
    /// # Arguments
    ///
    /// * `name` - Name of the program, which Window Maker uses for its settings
    ///
    /// # Returns
    ///
    /// `None` if there is no X server
    pub fn open(name: &str) -> Option<Self> {
        let name = c_string(name);
        // WINGs copies the arguments, and only keeps them to describe its windows.
        let mut arguments = [name.as_ptr().cast_mut(), ptr::null_mut()];
        let mut count = 1;
        // SAFETY: the name and arguments are zero-terminated and outlive the calls. The screen is
        // checked before it is used.
        unsafe {
            ffi::WMInitializeApplication(name.as_ptr(), &raw mut count, arguments.as_mut_ptr());
            let raw = ffi::WMOpenScreen(ptr::null());
            if raw.is_null() {
                return None;
            }
            let style = Style {
                regular: ffi::WMSystemFontOfSize(raw, TEXT_SIZE),
                bold: ffi::WMBoldSystemFontOfSize(raw, TEXT_SIZE),
                title: ffi::WMBoldSystemFontOfSize(raw, TITLE_SIZE),
                black: ffi::WMBlackColor(raw),
                dark_gray: ffi::WMDarkGrayColor(raw),
                gray: ffi::WMGrayColor(raw),
                white: ffi::WMWhiteColor(raw),
                red: ffi::WMCreateNamedColor(raw, c"#a00000".as_ptr(), 0),
            };
            Some(Self { raw, style })
        }
    }

    /// Handle events until the program exits.
    pub fn run(self) -> ! {
        // SAFETY: `raw` came from `WMOpenScreen`.
        unsafe { ffi::WMScreenMainLoop(self.raw) }
    }

    /// Create a hidden window with a title bar and a close button.
    pub fn window(self, title: &str, (width, height): (u32, u32)) -> Window {
        // SAFETY: the strings are copied by WINGs, and `raw` came from `WMOpenScreen`.
        unsafe {
            let raw = ffi::WMCreateWindowWithStyle(
                self.raw,
                c"notifications".as_ptr(),
                ffi::TITLED_AND_CLOSABLE,
            );
            ffi::WMSetWindowTitle(raw, c_string(title).as_ptr());
            ffi::WMResizeWidget(raw.cast(), width, height);
            Window { raw, screen: self }
        }
    }
}

/// A window, and the place where its widgets are created.
#[derive(Clone, Copy)]
pub struct Window {
    raw: *mut ffi::Window,
    screen: Screen,
}

impl Window {
    /// Finish the window. Call it once, after creating every widget.
    pub fn realize(self) {
        // SAFETY: `raw` came from `WMCreateWindowWithStyle`.
        unsafe {
            ffi::WMRealizeWidget(self.raw.cast());
            ffi::WMMapSubwidgets(self.raw.cast());
        }
    }

    /// Show the window with its top-left corner at a position on screen.
    pub fn show(self, (x, y): (i32, i32)) {
        // SAFETY: as in `realize`.
        unsafe {
            ffi::WMSetWindowUserPosition(self.raw, x, y);
            ffi::WMMoveWidget(self.raw.cast(), x, y);
            ffi::WMMapWidget(self.raw.cast());
        }
    }

    /// Hide the window.
    pub fn hide(self) {
        // SAFETY: as in `realize`.
        unsafe { ffi::WMUnmapWidget(self.raw.cast()) }
    }

    /// Call a closure when the user clicks the close button.
    pub fn on_close(self, run: impl Fn() + 'static) {
        // SAFETY: as in `realize`, and `on_action` accepts what `leak` returns.
        unsafe { ffi::WMSetWindowCloseAction(self.raw, on_action, leak(run)) }
    }

    /// Create a button.
    pub fn button(self, text: &str, place: Place, run: impl Fn() + 'static) -> Button {
        // SAFETY: as in `on_close`; the text is copied.
        unsafe {
            let raw = ffi::WMCreateCustomButton(self.raw.cast(), ffi::COMMAND_BUTTON);
            put(raw, place);
            ffi::WMSetButtonText(raw, c_string(text).as_ptr());
            ffi::WMSetButtonAction(raw, on_action, leak(run));
            Button(raw)
        }
    }

    /// Create an empty label.
    pub fn label(self, place: Place) -> Label {
        // SAFETY: `raw` came from `WMCreateWindowWithStyle`.
        let raw = unsafe { ffi::WMCreateLabel(self.raw.cast()) };
        put(raw, place);
        Label(raw)
    }

    /// Create an empty list of messages.
    pub fn list(self, place: Place, run: impl Fn() + 'static) -> List {
        let style = Box::into_raw(Box::new(self.screen.style));
        // SAFETY: as in `on_close`. `draw_row` finds the style that is hung on the list.
        unsafe {
            let raw = ffi::WMCreateList(self.raw.cast());
            ffi::WMHangData(raw.cast(), style.cast());
            ffi::WMSetListUserDrawProc(raw, draw_row);
            ffi::WMSetListUserDrawItemHeight(raw, ROW_HEIGHT);
            ffi::WMSetListAction(raw, on_action, leak(run));
            put(raw, place);
            List(raw)
        }
    }

    /// Create an empty text area that the user can only read.
    pub fn text(self, place: Place) -> Text {
        // SAFETY: `raw` came from `WMCreateWindowWithStyle`.
        unsafe {
            let raw = ffi::WMCreateTextForDocumentType(self.raw.cast(), None, None);
            put(raw, place);
            ffi::WMSetTextHasVerticalScroller(raw, 1);
            ffi::WMSetTextEditable(raw, 0);
            Text {
                raw,
                style: self.screen.style,
            }
        }
    }
}

/// A push button.
#[derive(Clone, Copy)]
pub struct Button(*mut ffi::Button);

impl Button {
    /// Allow clicks, or gray the button out.
    pub fn set_enabled(self, enabled: bool) {
        // SAFETY: the pointer came from `WMCreateCustomButton`.
        unsafe { ffi::WMSetButtonEnabled(self.0, c_int::from(enabled)) }
    }
}

/// A line of text.
#[derive(Clone, Copy)]
pub struct Label(*mut ffi::Label);

impl Label {
    /// Replace the text.
    pub fn set(self, text: &str) {
        // SAFETY: the pointer came from `WMCreateLabel`, and the text is copied.
        unsafe { ffi::WMSetLabelText(self.0, c_string(text).as_ptr()) }
    }
}

/// Text of one list row, with its columns joined.
pub fn row(mark: Mark, topic: &str, age: &str, title: &str) -> String {
    let mark = match mark {
        Mark::Read => "",
        Mark::Unread => "*",
        Mark::Urgent => "!",
    };
    // Whitespace in a title could otherwise look like a new column, or be drawn as a box.
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    [mark, topic, age, &title].join(&SEPARATOR.to_string())
}

/// A list of messages.
#[derive(Clone, Copy)]
pub struct List(*mut ffi::List);

impl List {
    /// Replace the rows, without scrolling.
    ///
    /// # Arguments
    ///
    /// * `rows` - Rows made by [`row`]
    /// * `selected` - Position of the row to select, if any
    pub fn set(self, rows: &[String], selected: Option<usize>) {
        // SAFETY: the pointer came from `WMCreateList`, and the rows are copied.
        unsafe {
            let position = ffi::WMGetListPosition(self.0);
            ffi::WMClearList(self.0);
            for row in rows {
                ffi::WMInsertListItem(self.0, -1, c_string(row).as_ptr());
            }
            if let Some(selected) = selected.and_then(|row| c_int::try_from(row).ok()) {
                ffi::WMSelectListItem(self.0, selected);
            }
            ffi::WMSetListPosition(self.0, position);
        }
    }

    /// Position of the selected row.
    pub fn selected(self) -> Option<usize> {
        // SAFETY: the pointer came from `WMCreateList`. WINGs returns -1 for no selection.
        usize::try_from(unsafe { ffi::WMGetListSelectedItemRow(self.0) }).ok()
    }
}

/// A text area.
#[derive(Clone, Copy)]
pub struct Text {
    raw: *mut ffi::Text,
    style: Style,
}

impl Text {
    /// Show a message: a gray line, a large bold one, and the text.
    pub fn set(self, origin: &str, title: &str, body: &str) {
        let style = self.style;
        // WINGs only starts a new line for a line break that comes before the text.
        let [title, body] = [title, body].map(|text| {
            if text.is_empty() {
                String::new()
            } else {
                format!("\n{text}")
            }
        });
        // SAFETY: the pointer came from `WMCreateTextForDocumentType`, and the text is copied. A
        // null pointer clears the text.
        unsafe {
            ffi::WMFreezeText(self.raw);
            ffi::WMAppendTextStream(self.raw, ptr::null());
            for (text, font, color) in [
                (origin, style.regular, style.dark_gray),
                (&title, style.title, style.black),
                (&body, style.regular, style.black),
            ] {
                ffi::WMSetTextDefaultFont(self.raw, font);
                ffi::WMSetTextDefaultColor(self.raw, color);
                ffi::WMAppendTextStream(self.raw, c_string(text).as_ptr());
            }
            ffi::WMThawText(self.raw);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_keeps_a_title_with_tabs_and_lines_in_one_column() {
        assert_eq!(
            row(Mark::Urgent, "cron", "5m", "a\tb\nc"),
            "!\tcron\t5m\ta b c"
        );
        assert_eq!(row(Mark::Read, "cron", "now", ""), "\tcron\tnow\t");
    }

    #[test]
    fn text_with_a_zero_byte_is_not_lost() {
        assert_eq!(c_string("a\0b").as_c_str(), c"ab");
    }
}
