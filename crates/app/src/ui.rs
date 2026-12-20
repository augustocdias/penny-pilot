//! The window: a sidebar over every screen, and the connection state at the bottom.

use gpui::{
    App, Bounds, Context, IntoElement, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, rgb, size,
};
use gpui_platform::application;

use crate::screens::Screen;
use crate::shell::{Connection, Shell};

pub struct ShellView {
    shell: Shell,
}

impl ShellView {
    pub fn new(shell: Shell) -> Self {
        Self { shell }
    }

    pub fn shell(&self) -> &Shell {
        &self.shell
    }

    fn status(&self) -> String {
        let url = self.shell.server_url();
        match self.shell.connection() {
            Connection::Connected { auth_mode, warning } => match warning {
                Some(warning) => format!("{url} — connected, auth mode {auth_mode} — {warning}"),
                None => format!("{url} — connected, auth mode {auth_mode}"),
            },
            Connection::Failed { message } => format!("{url} — {message}"),
        }
    }
}

impl Render for ShellView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = self.shell.screen();

        div()
            .flex()
            .size_full()
            .bg(rgb(0x1e1e2e))
            .text_color(rgb(0xcdd6f4))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(180.))
                    .p_3()
                    .gap_1()
                    .bg(rgb(0x181825))
                    .child(div().text_lg().child("Penny Pilot"))
                    .children(Screen::ALL.into_iter().map(|item| {
                        div()
                            .id(item.key())
                            .debug_selector(move || format!("nav-{}", item.key()))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(0x313244)))
                            .when(item == screen, |style| style.bg(rgb(0x313244)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.shell.show(item);
                                cx.notify();
                            }))
                            .child(item.title())
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .p_4()
                    .gap_2()
                    .child(div().text_2xl().child(screen.title()))
                    .child(div().text_sm().child(screen.placeholder()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x6c7086))
                            .child(self.status()),
                    ),
            )
    }
}

/// Open the shell window and run until it closes.
pub fn run(shell: Shell) {
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.), px(600.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        cx.open_window(options, |_, cx| cx.new(|_| ShellView::new(shell)))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
}
