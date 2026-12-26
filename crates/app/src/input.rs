use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, Hsla, KeyBinding, MouseButton, MouseDownEvent,
    Pixels, Point, ShapedLine, SharedString, TextRun, UTF16Selection, Window, actions, canvas, div,
    fill, point, prelude::*, px, rgba, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

actions!(
    rdm_input,
    [
        Backspace, Delete, Left, Right, Home, End, SelectAll, Paste, Copy, Cut, Submit
    ]
);

pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("RdmInput")),
        KeyBinding::new("delete", Delete, Some("RdmInput")),
        KeyBinding::new("left", Left, Some("RdmInput")),
        KeyBinding::new("right", Right, Some("RdmInput")),
        KeyBinding::new("home", Home, Some("RdmInput")),
        KeyBinding::new("end", End, Some("RdmInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("RdmInput")),
        KeyBinding::new("ctrl-a", SelectAll, Some("RdmInput")),
        KeyBinding::new("cmd-v", Paste, Some("RdmInput")),
        KeyBinding::new("ctrl-v", Paste, Some("RdmInput")),
        KeyBinding::new("cmd-c", Copy, Some("RdmInput")),
        KeyBinding::new("ctrl-c", Copy, Some("RdmInput")),
        KeyBinding::new("cmd-x", Cut, Some("RdmInput")),
        KeyBinding::new("ctrl-x", Cut, Some("RdmInput")),
        KeyBinding::new("enter", Submit, Some("RdmInput")),
    ]);
}

pub struct TextField {
    pub value: SharedString,
    pub placeholder: SharedString,
    focus: FocusHandle,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
    bounds: Option<Bounds<Pixels>>,
    line: Option<ShapedLine>,
    color: Hsla,
    placeholder_color: Hsla,
}
impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut App) -> Self {
        Self {
            value: "".into(),
            placeholder: placeholder.into(),
            focus: cx.focus_handle(),
            selection: 0..0,
            marked: None,
            bounds: None,
            line: None,
            color: rgba(0xe8eefbff).into(),
            placeholder_color: rgba(0x8796b0ff).into(),
        }
    }
    pub fn set(
        &mut self,
        value: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value: SharedString = value.into();
        self.value = value.replace(['\n', '\r'], " ").into();
        self.selection = self.value.len()..self.value.len();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    pub fn colors(&mut self, color: Hsla, placeholder: Hsla) {
        self.color = color;
        self.placeholder_color = placeholder;
    }
    fn utf16(&self, index: usize) -> usize {
        let mut index = index.min(self.value.len());
        while !self.value.is_char_boundary(index) {
            index -= 1;
        }
        self.value[..index].encode_utf16().count()
    }
    fn utf8(&self, index: usize) -> usize {
        let mut n = 0;
        let mut bytes = 0;
        for c in self.value.chars() {
            if n >= index {
                break;
            }
            n += c.len_utf16();
            bytes += c.len_utf8();
        }
        bytes
    }
    fn range16(&self, r: Range<usize>) -> Range<usize> {
        self.utf16(r.start)..self.utf16(r.end)
    }
    fn range8(&self, r: Range<usize>) -> Range<usize> {
        self.utf8(r.start)..self.utf8(r.end)
    }
    fn prev(&self) -> usize {
        self.value
            .grapheme_indices(true)
            .rev()
            .find_map(|(i, _)| (i < self.selection.start).then_some(i))
            .unwrap_or(0)
    }
    fn next(&self) -> usize {
        self.value
            .grapheme_indices(true)
            .find_map(|(i, _)| (i > self.selection.end).then_some(i))
            .unwrap_or(self.value.len())
    }
    fn move_to(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selection = index..index;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn backspace(&mut self, _: &Backspace, w: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            let p = self.prev();
            self.selection = p..self.selection.end;
        }
        self.replace_text_in_range(None, "", w, cx);
    }
    fn delete(&mut self, _: &Delete, w: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            let n = self.next();
            self.selection.end = n;
        }
        self.replace_text_in_range(None, "", w, cx);
    }
    fn left(&mut self, _: &Left, w: &mut Window, cx: &mut Context<Self>) {
        let p = self.prev();
        self.move_to(p, w, cx);
    }
    fn right(&mut self, _: &Right, w: &mut Window, cx: &mut Context<Self>) {
        let n = self.next();
        self.move_to(n, w, cx);
    }
    fn home(&mut self, _: &Home, w: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, w, cx);
    }
    fn end(&mut self, _: &End, w: &mut Window, cx: &mut Context<Self>) {
        let n = self.value.len();
        self.move_to(n, w, cx);
    }
    fn select_all(&mut self, _: &SelectAll, w: &mut Window, cx: &mut Context<Self>) {
        self.selection = 0..self.value.len();
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn paste(&mut self, _: &Paste, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|v| v.text()) {
            self.replace_text_in_range(None, &text.replace(['\n', '\r'], " "), w, cx);
        }
    }
    fn copy(&mut self, _: &Copy, _w: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.value[self.selection.clone()].to_owned(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.value[self.selection.clone()].to_owned(),
            ));
            self.replace_text_in_range(None, "", w, cx);
        }
    }
    fn mouse(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        w.focus(&self.focus, cx);
        let index = if self.value.is_empty() {
            0
        } else {
            self.bounds
                .zip(self.line.as_ref())
                .filter(|(_, l)| l.text == self.value)
                .and_then(|(b, l)| b.localize(&e.position).map(|p| l.closest_index_for_x(p.x)))
                .unwrap_or(self.value.len())
                .min(self.value.len())
        };
        self.move_to(index, w, cx);
    }
}
impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range8(r);
        *actual = Some(self.range16(r.clone()));
        Some(self.value[r].to_owned())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range16(self.selection.clone()),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range16(r.clone()))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = r
            .map(|r| self.range8(r))
            .or_else(|| self.marked.clone())
            .unwrap_or(self.selection.clone());
        let text = text.replace(['\n', '\r'], " ");
        let mut value = self.value.to_string();
        value.replace_range(r.clone(), &text);
        self.value = value.into();
        self.selection = r.start + text.len()..r.start + text.len();
        self.marked = None;
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = r
            .map(|r| self.range8(r))
            .or_else(|| self.marked.clone())
            .unwrap_or(self.selection.clone());
        let text = text.replace(['\n', '\r'], " ");
        let mut value = self.value.to_string();
        value.replace_range(r.clone(), &text);
        self.value = value.into();
        self.marked = if text.is_empty() {
            None
        } else {
            Some(r.start..r.start + text.len())
        };
        let insertion = self.utf16(r.start);
        let length = text.encode_utf16().count();
        self.selection = selected
            .map(|s| {
                self.utf8(insertion + s.start.min(length))..self.utf8(insertion + s.end.min(length))
            })
            .unwrap_or(r.start + text.len()..r.start + text.len());
        w.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        bounds: Bounds<Pixels>,
        _w: &mut Window,
        _c: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.range8(r);
        let line = self.line.as_ref()?;
        if !self.value.is_empty() && line.text != self.value {
            return None;
        }
        Some(Bounds::from_corners(
            point(bounds.left() + line.x_for_index(r.start), bounds.top()),
            point(bounds.left() + line.x_for_index(r.end), bounds.bottom()),
        ))
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _w: &mut Window,
        _c: &mut Context<Self>,
    ) -> Option<usize> {
        let b = self.bounds?;
        let line = self.line.as_ref()?;
        if self.value.is_empty() {
            return b.localize(&p).map(|_| 0);
        }
        if line.text != self.value {
            return None;
        }
        let p = b.localize(&p)?;
        Some(self.utf16(line.closest_index_for_x(p.x)))
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.selection = self.range8(r);
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.value.encode_utf16().count())
    }
}
impl Render for TextField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let pre = entity.clone();
        let paint = entity.clone();
        let color = self.color;
        let placeholder_color = self.placeholder_color;
        div()
            .id("rdm-field")
            .key_context("RdmInput")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .overflow_hidden()
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse))
            .child(
                canvas(
                    move |_, w, cx| {
                        let field = pre.read(cx);
                        let display = if field.value.is_empty() {
                            field.placeholder.clone()
                        } else {
                            field.value.clone()
                        };
                        let style = w.text_style();
                        let run = TextRun {
                            len: display.len(),
                            font: style.font(),
                            color: if field.value.is_empty() {
                                placeholder_color
                            } else {
                                color
                            },
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = w.text_system().shape_line(
                            display,
                            style.font_size.to_pixels(w.rem_size()),
                            &[run],
                            None,
                        );
                        (line, field.selection.clone(), field.value.is_empty())
                    },
                    move |bounds, (line, selection, empty), w, cx| {
                        let focus = paint.read(cx).focus.clone();
                        w.handle_input(&focus, ElementInputHandler::new(bounds, paint.clone()), cx);
                        let _ = line.paint(
                            bounds.origin,
                            w.line_height(),
                            gpui::TextAlign::Left,
                            None,
                            w,
                            cx,
                        );
                        if focus.is_focused(w) {
                            if selection.is_empty() {
                                let x = if empty {
                                    px(0.)
                                } else {
                                    line.x_for_index(selection.start)
                                };
                                w.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.left() + x, bounds.top()),
                                        size(px(1.5), bounds.bottom() - bounds.top()),
                                    ),
                                    rgba(0xff865bff),
                                ));
                            } else {
                                let a = line.x_for_index(selection.start);
                                let b = line.x_for_index(selection.end);
                                w.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(bounds.left() + a, bounds.top()),
                                        point(bounds.left() + b, bounds.bottom()),
                                    ),
                                    rgba(0xff865b40),
                                ));
                            }
                        }
                        paint.update(cx, |field, _| {
                            field.line = Some(line);
                            field.bounds = Some(bounds);
                        });
                    },
                )
                .w_full()
                .h(px(24.)),
            )
    }
}

pub fn value(entity: &Entity<TextField>, cx: &App) -> String {
    entity.read(cx).value.to_string()
}
pub fn set(
    entity: &Entity<TextField>,
    value: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    entity.update(cx, |field, cx| field.set(value, window, cx));
}
