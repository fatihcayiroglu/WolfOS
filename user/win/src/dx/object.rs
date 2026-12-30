//! What all objects of Direct3D and DXGI have in common: how often the program
//! holds them, which interfaces they have, and what a program keeps with them.

use alloc::{boxed::Box, vec::Vec};
use core::cell::{Cell, RefCell};
use core::ops::Deref;

use super::chain::Chain;
use super::context::Context;
use super::device::{Device, InputLayout, Query, Resource, State, View};
use crate::{Unread, Word};
use crate::ole;
use crate::raw::{bytes, get, maybe, put, room};
use wolfos_wolfdx::shader::Shader;

pub const OK: u32 = 0;
pub const NOT_THERE: u32 = 0x8000_4001;
pub const NO_INTERFACE: u32 = 0x8000_4002;
pub const POINTER: u32 = 0x8000_4003;
pub const FAIL: u32 = 0x8000_4005;
pub const NO_MEMORY: u32 = 0x8007_000e;
pub const INVALID: u32 = 0x8007_0057;
/// DXGI_ERROR_*
pub const INVALID_CALL: u32 = 0x887a_0001;
pub const NOT_FOUND: u32 = 0x887a_0002;
pub const MORE_DATA: u32 = 0x887a_0003;
pub const UNSUPPORTED: u32 = 0x887a_0004;
pub const NOT_NOW: u32 = 0x887a_0022;
pub const NO_LAYERS: u32 = 0x887a_002d;

/// Interfaces, by the 16 bytes of their names.
pub mod id {
    pub const UNKNOWN: u128 = 0x46000000_000000c0_00000000_00000000;
    pub const DEVICE_CHILD: u128 = 0xaeded5b0_cf44c8bc_489b16b0_1841e5c8;
    pub const RESOURCE: u128 = 0x2d866a02_455e7bb4_4952d12b_dc8e63f3;
    pub const BUFFER: u128 = 0x37b02207_35eb50a2_4fcdd1ee_48570b85;
    pub const TEXTURE_1: u128 = 0x4c56eff2_9a43c8a4_4f75c6b3_f8fb5c27;
    pub const TEXTURE_2: u128 = 0x9c4fd335_9548b49a_4e89d208_6f15aaf2;
    pub const TEXTURE_3: u128 = 0x0e256ebe_ab9dafa8_4357f56d_037e866e;
    pub const VIEW: u128 = 0xd18ee0eb_dba9f4b7_412bbb2e_839d1216;
    pub const RESOURCE_VIEW: u128 = 0xb2104741_d736cab1_4e1a8192_b0e06fe0;
    pub const TARGET_VIEW: u128 = 0x64c16c51_b4d75b87_48650b8d_dfdba067;
    pub const DEPTH_VIEW: u128 = 0xb6a9844f_b925adaf_48c31876_9fdac92a;
    pub const UNORDERED_VIEW: u128 = 0x80630a01_16f31186_48f67f5c_28acf509;
    pub const VERTEX_SHADER: u128 = 0xf3728b92_f8229788_4289d678_3b301d64;
    pub const HULL_SHADER: u128 = 0xddd5b35c_e4bb6482_4c8e628a_8e5c6061;
    pub const DOMAIN_SHADER: u128 = 0xfa8c26ce_ee317799_490c0f36_f582c508;
    pub const GEOMETRY_SHADER: u128 = 0x5c27705b_792e02ba_4022effb_38325b96;
    pub const PIXEL_SHADER: u128 = 0x8cae2591_7cdbd493_4f3351dc_ea82e40d;
    pub const COMPUTE_SHADER: u128 = 0x69498ed3_de1f01bd_495ec2bd_4f5b196e;
    pub const INPUT_LAYOUT: u128 = 0xb7073e2a_e85d26bd_40254cf0_e4819ddc;
    pub const SAMPLER: u128 = 0xa5e3b4f9_d0f01098_4487564c_da6fea51;
    pub const BLEND: u128 = 0x9acd010f_64a0458f_4159347d_75b68faa;
    pub const BLEND_1: u128 = 0xe97728de_c9e3e785_401dda55_cc86fabe;
    pub const RASTERIZER: u128 = 0xe76e0b20_04fc06b5_4d8fab1a_9bb4ab81;
    pub const RASTERIZER_1: u128 = 0x6efd6a25_be9c42b0_418c5039_1217d7a6;
    pub const DEPTH_STENCIL: u128 = 0xf1fdcbb2_4bf6a29a_4e1c8d8f_03823efb;
    pub const ASYNCHRONOUS: u128 = 0x3bddf633_131b989c_42581e15_4b35d0cd;
    pub const QUERY: u128 = 0xfd0a5608_d1444db8_425e87b7_d6c00747;
    pub const PREDICATE: u128 = 0xe290e45f_ab8baa81_4d869f77_9eb576dd;
    pub const DEVICE: u128 = 0x40f1bbf9_9d815382_4e88ac77_db6f6ddb;
    pub const DEVICE_1: u128 = 0x86e6cbbd_bda99ca4_43d608ef_a04bfb29;
    pub const CONTEXT: u128 = 0xda906179_f826af8e_44fbe089_c0bfa96c;
    pub const CONTEXT_1: u128 = 0xe190fa8c_8b386b8e_4082b5fb_bb2c6faa;
    pub const DXGI_OBJECT: u128 = 0x2e7aa643_eb28e09b_463976f3_aec22fb8;
    pub const DXGI_CHILD: u128 = 0xa6f19229_d6186cbb_4d58f9de_3d3e0379;
    pub const DXGI_RESOURCE: u128 = 0x0b96d88b_7f8a1fb4_4e50482e_035f3ab4;
    pub const DXGI_SURFACE: u128 = 0xec60d2bb_239e47bf_48896ac3_cafcb56c;
    pub const DXGI_DEVICE: u128 = 0x4cc8445f_fd88328c_44e61377_54ec77fa;
    pub const DXGI_DEVICE_1: u128 = 0x2c39b443_010728ba_48ba6276_77db970f;
    pub const ADAPTER: u128 = 0xc04d53e8_989714bd_4ccf12ac_2411e7e1;
    pub const ADAPTER_1: u128 = 0x051a0179_6808fd91_46263839_29038f61;
    pub const ADAPTER_2: u128 = 0xb5ace5f8_5fe04486_4b84fa0e_0aa1ae0a;
    pub const ADAPTER_3: u128 = 0xfd933ece_538098a7_43101392_645967a4;
    pub const OUTPUT: u128 = 0xaa1302c2_8d5a528d_4690c735_ae02eedb;
    pub const FACTORY: u128 = 0x69e31a32_aec91ab2_44ae21c7_7b7166ec;
    pub const FACTORY_1: u128 = 0x87b3d183_3c2529a8_4dbaf26f_770aae78;
    pub const FACTORY_2: u128 = 0xd0a636fa_3036b087_4c48e072_50c83a1c;
    pub const FACTORY_3: u128 = 0xbd37b895_aa47ca86_4c7dcd46_25483823;
    pub const FACTORY_4: u128 = 0x8a16e539_ca210cbf_464fef36_1bc6ea02;
    pub const FACTORY_5: u128 = 0x8d83f875_cd84fd87_4dcaee65_7632e1f5;
    pub const FACTORY_6: u128 = 0x171d0a0a_90773cb0_44a9ff09_c1b6694f;
    pub const CHAIN: u128 = 0x6a88b823_9d6a04aa_4c0ad2e7_310d36a0;
    pub const CHAIN_1: u128 = 0xaaf4e6cf_550a3a98_48760d42_790a45f7;
    pub const CHAIN_2: u128 = 0xe78db99f_597931b3_4946199f_a8be2ac4;
    pub const CHAIN_3: u128 = 0xb1da0e17_a07d36b2_4ab0f1f8_94d99bdb;
}

/// The functions of an interface.
#[repr(transparent)]
pub struct Table<const N: usize>(pub [*const (); N]);
// SAFETY: addresses of functions, which never change.
unsafe impl<const N: usize> Sync for Table<N> {}

/// What an object is.
pub enum Kind {
    Factory,
    Adapter,
    Output,
    Device(Box<Device>),
    Context(Box<Context>),
    Resource(Resource),
    View(View),
    Shader(Box<Shader>, Option<super::device::Captures>),
    InputLayout(InputLayout),
    State(State),
    Query(Query),
    Chain(Chain),
}

/// What a program is given the address of: where the functions are, and whose.
#[repr(C)]
struct Face {
    table: *const (),
    of: Cell<*const Object>,
}
pub struct Object {
    faces: [Face; 3],
    /// How often the program holds it, and how often other objects do.
    refs: Cell<u32>,
    kept: Cell<u32>,
    /// What this is part of, and holds while the program holds this.
    parent: Option<Held>,
    pub kind: Kind,
    own: RefCell<Vec<(u128, Own)>>,
}
/// What a program keeps with an object: bytes, or an object of its own.
enum Own {
    Bytes(Vec<u8>),
    Object(Word),
}
impl Drop for Own {
    fn drop(&mut self) {
        if let Self::Object(object) = self {
            ole::release(*object);
        }
    }
}

/// An object that another one holds.
pub struct Held(*const Object);
impl Held {
    pub fn new(object: &Object) -> Self {
        object.kept.set(object.kept.get() + 1);
        Self(object)
    }
}
impl Deref for Held {
    type Target = Object;
    fn deref(&self) -> &Object {
        // SAFETY: it stays while `kept` counts this one.
        unsafe { &*self.0 }
    }
}
impl Clone for Held {
    fn clone(&self) -> Self {
        Self::new(self)
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        let object = self.0;
        self.kept.set(self.kept.get() - 1);
        free(object);
    }
}
/// End an object that nobody holds.
fn free(object: *const Object) {
    // SAFETY: it is there until the line below.
    let unheld = unsafe { (*object).refs.get() == 0 && (*object).kept.get() == 0 };
    if unheld {
        // SAFETY: made by `Box` in `Object::make`, and nobody knows it any more.
        drop(unsafe { Box::from_raw(object.cast_mut()) });
    }
}

/// The object whose interface a program names.
pub fn of(this: Word) -> &'static Object {
    // SAFETY: the program says that it is an object of ours that it holds.
    unsafe { &*get((this as *const Face).cast::<*const Object>().wrapping_add(1)) }
}
/// The same where it may be none.
pub fn maybe_of(this: Word) -> Option<&'static Object> {
    (this != 0).then(|| of(this))
}

impl Object {
    /// A new one, which nobody holds yet.
    pub fn make(kind: Kind, parent: Option<&Object>) -> &'static Object {
        let faces = kind.tables().map(|table| Face { table, of: Cell::new(core::ptr::null()) });
        let object = Box::leak(Box::new(Object { faces, refs: Cell::new(0), kept: Cell::new(0), parent: parent.map(Held::new), kind, own: RefCell::new(Vec::new()) }));
        object.faces.iter().for_each(|f| f.of.set(object));
        object
    }
    fn face(&self, n: usize) -> Word {
        (&raw const self.faces[n]) as Word
    }
    /// Its address for the program, which holds it once more now.
    pub fn given(&self) -> Word {
        self.take();
        self.face(0)
    }
    /// Give it where the program wants it; or, if it does not, forget it.
    pub fn give(&self, to: *mut Word) -> u32 {
        if to.is_null() {
            free(self);
            return POINTER;
        }
        put(to, self.given());
        OK
    }
    pub fn take(&self) -> u32 {
        if self.refs.get() == 0
            && let Some(parent) = &self.parent
        {
            parent.take();
        }
        self.refs.set(self.refs.get() + 1);
        self.refs.get()
    }
    pub fn release(&self) -> u32 {
        let left = self.refs.get().saturating_sub(1);
        self.refs.set(left);
        if left == 0 {
            // It may be the last that holds its parent, which must stay until
            // this one is gone.
            let (own, parent) = (Held::new(self), self.parent.clone());
            if let Kind::Device(device) = &self.kind {
                // What is still set there holds the device itself.
                drop(device.context.take());
            }
            drop(own);
            if let Some(parent) = parent {
                parent.release();
            }
        }
        left
    }
    /// Does the program hold it, or anything beside the one that made it?
    pub fn in_use(&self) -> bool {
        self.refs.get() != 0 || self.kept.get() > 1
    }
    pub fn parent(&self) -> Option<&Object> {
        self.parent.as_deref()
    }
    /// One interface of it, held once more; none if it has no such.
    pub fn ask(&self, name: u128) -> Option<Word> {
        let n = self.kind.interfaces(name)?;
        self.take();
        Some(self.face(n))
    }
    pub fn same(&self, other: &Object) -> bool {
        core::ptr::eq(self, other)
    }

    pub fn device(&self) -> &Device {
        match &self.kind {
            Kind::Device(device) => device,
            _ => panic!("not a device"),
        }
    }
    pub fn context(&self) -> &Context {
        match &self.kind {
            Kind::Context(context) => context,
            _ => panic!("not a context"),
        }
    }
    pub fn resource(&self) -> Option<&Resource> {
        if let Kind::Resource(resource) = &self.kind { Some(resource) } else { None }
    }
    pub fn view(&self) -> Option<&View> {
        if let Kind::View(view) = &self.kind { Some(view) } else { None }
    }
    pub fn shader(&self) -> Option<&Shader> {
        if let Kind::Shader(shader, _) = &self.kind { Some(shader) } else { None }
    }
    pub fn query(&self) -> Option<&Query> {
        if let Kind::Query(query) = &self.kind { Some(query) } else { None }
    }
}

impl Kind {
    fn tables(&self) -> [*const (); 3] {
        use super::{chain, context, device};
        fn at<const N: usize>(table: &'static Table<N>) -> *const () {
            table.0.as_ptr().cast()
        }
        let one = |first| [first, first, first];
        match self {
            Self::Factory => one(at(&chain::FACTORY)),
            Self::Adapter => one(at(&chain::ADAPTER)),
            Self::Output => one(at(&chain::OUTPUT)),
            Self::Device(_) => [at(&device::DEVICE), at(&chain::DEVICE), at(&chain::DEVICE)],
            Self::Context(_) => one(at(&context::CONTEXT)),
            Self::Resource(_) => [at(&device::RESOURCE), at(&chain::RESOURCE), at(&chain::SURFACE)],
            Self::View(_) => one(at(&device::VIEW)),
            Self::Shader(..) | Self::InputLayout(_) => one(at(&device::CHILD)),
            Self::State(_) => one(at(&device::STATE)),
            Self::Query(_) => one(at(&device::QUERY)),
            Self::Chain(_) => one(at(&chain::CHAIN)),
        }
    }
    /// Which face has the interface.
    fn interfaces(&self, name: u128) -> Option<usize> {
        use super::device::{Shape, ViewOf};
        use wolfos_wolfdx::shader::Stage;
        let own: &[u128] = match self {
            Self::Factory => &[id::FACTORY, id::FACTORY_1, id::FACTORY_2, id::FACTORY_3, id::FACTORY_4, id::FACTORY_5, id::FACTORY_6, id::DXGI_OBJECT],
            Self::Adapter => &[id::ADAPTER, id::ADAPTER_1, id::ADAPTER_2, id::ADAPTER_3, id::DXGI_OBJECT],
            Self::Output => &[id::OUTPUT, id::DXGI_OBJECT],
            Self::Device(_) => {
                if matches!(name, id::DXGI_DEVICE | id::DXGI_DEVICE_1 | id::DXGI_OBJECT) {
                    return Some(1);
                }
                &[id::DEVICE, id::DEVICE_1]
            }
            Self::Context(_) => &[id::CONTEXT, id::CONTEXT_1, id::DEVICE_CHILD],
            Self::Resource(resource) => {
                if matches!(name, id::DXGI_RESOURCE | id::DXGI_CHILD | id::DXGI_OBJECT) {
                    return Some(1);
                }
                if name == id::DXGI_SURFACE && resource.is_surface() {
                    return Some(2);
                }
                match resource.shape {
                    Shape::Buffer => &[id::BUFFER, id::RESOURCE, id::DEVICE_CHILD],
                    Shape::One => &[id::TEXTURE_1, id::RESOURCE, id::DEVICE_CHILD],
                    Shape::Two => &[id::TEXTURE_2, id::RESOURCE, id::DEVICE_CHILD],
                    Shape::Three => &[id::TEXTURE_3, id::RESOURCE, id::DEVICE_CHILD],
                }
            }
            Self::View(view) => match view.of {
                ViewOf::Resource => &[id::RESOURCE_VIEW, id::VIEW, id::DEVICE_CHILD],
                ViewOf::Target => &[id::TARGET_VIEW, id::VIEW, id::DEVICE_CHILD],
                ViewOf::Depth => &[id::DEPTH_VIEW, id::VIEW, id::DEVICE_CHILD],
                ViewOf::Unordered => &[id::UNORDERED_VIEW, id::VIEW, id::DEVICE_CHILD],
            },
            Self::Shader(shader, captures) => match shader.stage {
                _ if captures.is_some() => &[id::GEOMETRY_SHADER, id::DEVICE_CHILD],
                Stage::Vertex => &[id::VERTEX_SHADER, id::DEVICE_CHILD],
                Stage::Hull => &[id::HULL_SHADER, id::DEVICE_CHILD],
                Stage::Domain => &[id::DOMAIN_SHADER, id::DEVICE_CHILD],
                Stage::Geometry => &[id::GEOMETRY_SHADER, id::DEVICE_CHILD],
                Stage::Pixel => &[id::PIXEL_SHADER, id::DEVICE_CHILD],
                Stage::Compute => &[id::COMPUTE_SHADER, id::DEVICE_CHILD],
            },
            Self::InputLayout(_) => &[id::INPUT_LAYOUT, id::DEVICE_CHILD],
            Self::State(state) => match state {
                State::Blend(..) => &[id::BLEND, id::BLEND_1, id::DEVICE_CHILD],
                State::Raster(..) => &[id::RASTERIZER, id::RASTERIZER_1, id::DEVICE_CHILD],
                State::DepthStencil(..) => &[id::DEPTH_STENCIL, id::DEVICE_CHILD],
                State::Sampler(..) => &[id::SAMPLER, id::DEVICE_CHILD],
            },
            Self::Query(query) if query.is_predicate() => &[id::PREDICATE, id::QUERY, id::ASYNCHRONOUS, id::DEVICE_CHILD],
            Self::Query(_) => &[id::QUERY, id::ASYNCHRONOUS, id::DEVICE_CHILD],
            Self::Chain(_) => &[id::CHAIN, id::CHAIN_1, id::CHAIN_2, id::CHAIN_3, id::DXGI_CHILD, id::DXGI_OBJECT],
        };
        (name == id::UNKNOWN || own.contains(&name)).then_some(0)
    }
}

// The functions that all of them have.

pub extern "win64" fn query_interface(this: Word, name: *const u128, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    match of(this).ask(get(name)) {
        Some(face) => {
            put(to, face);
            OK
        }
        None => {
            put(to, 0);
            NO_INTERFACE
        }
    }
}
pub extern "win64" fn add_ref(this: Word) -> u32 {
    of(this).take()
}
pub extern "win64" fn release(this: Word) -> u32 {
    of(this).release()
}
/// ID3D11DeviceChild::GetDevice
pub extern "win64" fn get_device(this: Word, to: *mut Word) {
    let mut at = of(this);
    while let Some(parent) = at.parent() {
        at = parent;
        if matches!(at.kind, Kind::Device(_)) {
            put(to, at.given());
            return;
        }
    }
    put(to, 0);
}
/// IDXGIDeviceSubObject::GetDevice
pub extern "win64" fn get_device_as(this: Word, name: *const u128, to: *mut Word) -> u32 {
    let mut device = 0;
    get_device(this, &mut device);
    if device == 0 {
        put(to, 0);
        return NOT_FOUND;
    }
    let answer = query_interface(device, name, to);
    release(device);
    answer
}
/// IDXGIObject::GetParent
pub extern "win64" fn get_parent(this: Word, name: *const u128, to: *mut Word) -> u32 {
    let object = of(this);
    let parent = if let Kind::Chain(chain) = &object.kind { Some(&*chain.factory) } else { object.parent() };
    put(to, 0);
    match parent.map(|p| p.ask(get(name))) {
        Some(Some(face)) => {
            put(to, face);
            OK
        }
        _ => NO_INTERFACE,
    }
}
pub extern "win64" fn set_own(this: Word, name: *const u128, count: u32, from: *const u8) -> u32 {
    let mut own = of(this).own.borrow_mut();
    let name = get(name);
    own.retain(|o| o.0 != name);
    if !from.is_null() {
        own.push((name, Own::Bytes(bytes(from, count as usize).to_vec())));
    }
    OK
}
pub extern "win64" fn set_own_object(this: Word, name: *const u128, object: Word) -> u32 {
    if object != 0 {
        ole::add_ref(object);
    }
    let name = get(name);
    let mut old = Vec::new();
    {
        let mut own = of(this).own.borrow_mut();
        if let Some(at) = own.iter().position(|o| o.0 == name) {
            old.push(own.remove(at));
        }
        if object != 0 {
            own.push((name, Own::Object(object)));
        }
    }
    // The program's own code may run now.
    drop(old);
    OK
}
pub extern "win64" fn get_own(this: Word, name: *const u128, count: *mut u32, to: *mut u8) -> u32 {
    let own = of(this).own.borrow();
    let name = get(name);
    let Some((_, found)) = own.iter().find(|o| o.0 == name) else {
        maybe(count, 0);
        return NOT_FOUND;
    };
    let (object, long);
    let from: &[u8] = match found {
        Own::Bytes(bytes) => bytes,
        Own::Object(at) => {
            object = *at;
            long = object.to_le_bytes();
            &long
        }
    };
    let there = get(count) as usize;
    put(count, from.len() as u32);
    if to.is_null() {
        return OK;
    }
    if there < from.len() {
        return MORE_DATA;
    }
    if let Own::Object(object) = found {
        ole::add_ref(*object);
    }
    room(to, from.len()).copy_from_slice(from);
    OK
}

/// For functions that say that they cannot.
pub extern "win64" fn not_there<const N: usize>(_: Unread<N>) -> u32 {
    NOT_THERE
}
