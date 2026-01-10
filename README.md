# brush

Adwaita MS Paint

Developed as a broader inquest into using [libadwaita](https://gnome.pages.gitlab.gnome.org/libadwaita/), adhering to the [GNOME HIG](https://developer.gnome.org/hig/), as a modern GNOME Rust application.

## Build

Rust, GTK4, and libadwaita are required.

- Fedora: `sudo dnf install gtk4-devel libadwaita-devel rust cargo`

This project is easy to build using [GNOME Builder](https://apps.gnome.org/Builder/), Otherwise, you can setup & run Brush with the following:

```bash
meson setup target -Dbuildtype=debug --prefix="$HOME/.local" # Setup
ninja install -C target # Build
cargo run # Run
```

## License

Brush is licensed under the [GPL v3.0 license](https://github.com/rjindael/shambhala/blob/trunk/COPYING). A copy of it has been included with Brush.
