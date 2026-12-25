//! A sink that can be told not to say where it is, as a real one does not for an instant while it is being
//! moved or opened again; it can be moved all the same.

use std::sync::atomic::{AtomicBool, Ordering};

use gstreamer as gst;
use gstreamer::{prelude::*, subclass::prelude::*};

#[derive(Default)]
pub struct Lost(AtomicBool);

#[glib::object_subclass]
impl ObjectSubclass for Lost {
    const NAME: &'static str = "OndaTestLost";
    type Type = LostSink;
    type ParentType = gst::Bin;
}
impl ObjectImpl for Lost {}
impl GstObjectImpl for Lost {}
impl ElementImpl for Lost {
    fn query(&self, query: &mut gst::QueryRef) -> bool {
        let asks = matches!(query.view(), gst::QueryView::Position(_));
        !(asks && self.0.load(Ordering::SeqCst)) && self.parent_query(query)
    }
}
impl BinImpl for Lost {}

glib::wrapper! {
    pub struct LostSink(ObjectSubclass<Lost>) @extends gst::Bin, gst::Element, gst::Object;
}

impl LostSink {
    pub fn over(sink: &gst::Element) -> Self {
        let bin: Self = glib::Object::new();
        bin.add(sink).unwrap();
        let pad = gst::GhostPad::with_target(&sink.static_pad("sink").unwrap()).unwrap();
        bin.add_pad(&pad).unwrap();
        bin
    }

    pub fn lose(&self, lost: bool) {
        self.imp().0.store(lost, Ordering::SeqCst);
    }
}
