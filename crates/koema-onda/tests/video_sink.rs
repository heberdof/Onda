//! The element that hands the video to GTK 4 is inside the program, not a package of the system.

#[test]
fn the_video_sink_for_gtk4_is_linked_into_the_program() {
    gstreamer::init().expect("GStreamer starts");
    gstgtk4::plugin_register_static().expect("the plugin registers");
    gstreamer::ElementFactory::make("gtk4paintablesink")
        .build()
        .expect("the sink is made");
}
