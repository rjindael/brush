use adw::prelude::*;

use adw::{Application, ApplicationWindow, HeaderBar};
use gtk::{Box, Orientation};

fn main() {
    let application = Application::builder()
        .application_id("com.rjindael.Brush")
        .build();

    application.connect_activate(|app| {
        let content = Box::new(Orientation::Vertical, 0); // hold all content in a box
        content.append(&HeaderBar::new()); // adwaitas' ApplicationWindow does not include a HeaderBar

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Brush")
            .default_height(800)
            .default_width(600)
            .content(&content)
            .build();

        window.present();
    });

    application.run();
}
