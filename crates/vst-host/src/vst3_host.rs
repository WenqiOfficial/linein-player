use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use vst3::{
    Class, ComPtr, ComRef, ComWrapper,
    Steinberg::{Vst::*, *},
};

pub(crate) struct MemoryStream(Mutex<Cursor<Vec<u8>>>);
impl Class for MemoryStream {
    type Interfaces = (IBStream,);
}
impl MemoryStream {
    pub fn new(bytes: &[u8]) -> ComWrapper<Self> {
        ComWrapper::new(Self(Mutex::new(Cursor::new(bytes.to_vec()))))
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().get_ref().clone()
    }
}
impl IBStreamTrait for MemoryStream {
    unsafe fn read(&self, buffer: *mut c_void, count: i32, done: *mut i32) -> tresult {
        if let Some(done) = done.as_mut() {
            *done = 0;
        }
        if count == 0 {
            return kResultOk;
        }
        if buffer.is_null() || count < 0 {
            return kInvalidArgument;
        }
        let out = std::slice::from_raw_parts_mut(buffer.cast(), count as usize);
        match self.0.lock().read(out) {
            Ok(bytes) => {
                if let Some(done) = done.as_mut() {
                    *done = bytes as i32;
                }
                if bytes > 0 {
                    kResultOk
                } else {
                    kResultFalse
                }
            }
            Err(_) => kResultFalse,
        }
    }
    unsafe fn write(&self, buffer: *mut c_void, count: i32, done: *mut i32) -> tresult {
        if let Some(done) = done.as_mut() {
            *done = 0;
        }
        if count == 0 {
            return kResultOk;
        }
        let mut stream = self.0.lock();
        if count < 0
            || buffer.is_null()
            || stream.position().saturating_add(count as u64) > 64 * 1024 * 1024
        {
            return kInvalidArgument;
        }
        if stream
            .write_all(std::slice::from_raw_parts(buffer.cast(), count as usize))
            .is_err()
        {
            return kResultFalse;
        }
        if let Some(done) = done.as_mut() {
            *done = count;
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: i64, mode: i32, result: *mut i64) -> tresult {
        let origin = match mode {
            0 if pos >= 0 => SeekFrom::Start(pos as u64),
            1 => SeekFrom::Current(pos),
            2 => SeekFrom::End(pos),
            _ => return kInvalidArgument,
        };
        match self.0.lock().seek(origin) {
            Ok(position) => {
                if let Some(result) = result.as_mut() {
                    *result = position as i64;
                }
                kResultOk
            }
            Err(_) => kInvalidArgument,
        }
    }
    unsafe fn tell(&self, pos: *mut i64) -> tresult {
        if let Some(pos) = pos.as_mut() {
            *pos = self.0.lock().position() as i64;
            kResultOk
        } else {
            kInvalidArgument
        }
    }
}

pub(crate) struct Host;
impl Class for Host {
    type Interfaces = (IHostApplication,);
}
impl IHostApplicationTrait for Host {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let Some(name) = name.as_mut() else {
            return kInvalidArgument;
        };
        name.fill(0);
        for (dest, ch) in name.iter_mut().zip("LineIn Player".encode_utf16()) {
            *dest = ch;
        }
        kResultOk
    }
    unsafe fn createInstance(
        &self,
        class: *mut TUID,
        interface: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        let Some(out) = obj.as_mut() else {
            return kInvalidArgument;
        };
        *out = std::ptr::null_mut();
        if class.is_null() || interface.is_null() || *class != *interface {
            return kNoInterface;
        }
        let attributes = || {
            ComWrapper::new(Attributes::default())
                .to_com_ptr::<IAttributeList>()
                .unwrap()
        };
        *out = if *class == IMessage_iid {
            ComWrapper::new(Message {
                name: Mutex::new(CString::default()),
                attributes: attributes(),
            })
            .to_com_ptr::<IMessage>()
            .unwrap()
            .into_raw()
            .cast()
        } else if *class == IAttributeList_iid {
            attributes().into_raw().cast()
        } else {
            return kNoInterface;
        };
        kResultOk
    }
}

struct Message {
    name: Mutex<CString>,
    attributes: ComPtr<IAttributeList>,
}
impl Class for Message {
    type Interfaces = (IMessage,);
}
impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.name.lock().as_ptr()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        if !id.is_null() {
            *self.name.lock() = CStr::from_ptr(id).into();
        }
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.as_ptr()
    }
}

enum Attribute {
    Int(i64),
    Float(f64),
    Text(Vec<u16>),
    Binary(Vec<u8>),
}
#[derive(Default)]
struct Attributes(Mutex<HashMap<Vec<u8>, Attribute>>);
impl Class for Attributes {
    type Interfaces = (IAttributeList,);
}
impl Attributes {
    unsafe fn set(&self, id: *const c_char, value: Attribute) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.0
            .lock()
            .insert(CStr::from_ptr(id).to_bytes().into(), value);
        kResultOk
    }
    unsafe fn read(&self, id: *const c_char, read: impl FnOnce(&Attribute) -> bool) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        if self
            .0
            .lock()
            .get(CStr::from_ptr(id).to_bytes())
            .is_some_and(read)
        {
            kResultOk
        } else {
            kResultFalse
        }
    }
}
impl IAttributeListTrait for Attributes {
    unsafe fn setInt(&self, id: *const c_char, value: i64) -> tresult {
        self.set(id, Attribute::Int(value))
    }
    unsafe fn getInt(&self, id: *const c_char, out: *mut i64) -> tresult {
        self.read(id, |attr| {
            if let (Attribute::Int(value), Some(out)) = (attr, out.as_mut()) {
                *out = *value;
                true
            } else {
                false
            }
        })
    }
    unsafe fn setFloat(&self, id: *const c_char, value: f64) -> tresult {
        self.set(id, Attribute::Float(value))
    }
    unsafe fn getFloat(&self, id: *const c_char, out: *mut f64) -> tresult {
        self.read(id, |attr| {
            if let (Attribute::Float(value), Some(out)) = (attr, out.as_mut()) {
                *out = *value;
                true
            } else {
                false
            }
        })
    }
    unsafe fn setString(&self, id: *const c_char, string: *const u16) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut length = 0;
        while length < 1048576 && *string.add(length) != 0 {
            length += 1;
        }
        self.set(
            id,
            Attribute::Text(std::slice::from_raw_parts(string, length).into()),
        )
    }
    unsafe fn getString(&self, id: *const c_char, string: *mut u16, bytes: u32) -> tresult {
        if string.is_null() || bytes < 2 {
            return kInvalidArgument;
        }
        self.read(id, |attr| {
            if let Attribute::Text(value) = attr {
                let count = value.len().min(bytes as usize / 2 - 1);
                std::ptr::copy_nonoverlapping(value.as_ptr(), string, count);
                *string.add(count) = 0;
                true
            } else {
                false
            }
        })
    }
    unsafe fn setBinary(&self, id: *const c_char, data: *const c_void, bytes: u32) -> tresult {
        if bytes > 64 * 1024 * 1024 || (bytes > 0 && data.is_null()) {
            return kInvalidArgument;
        }
        self.set(
            id,
            Attribute::Binary(if bytes == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(data.cast(), bytes as usize).into()
            }),
        )
    }
    unsafe fn getBinary(
        &self,
        id: *const c_char,
        data: *mut *const c_void,
        bytes: *mut u32,
    ) -> tresult {
        if data.is_null() || bytes.is_null() {
            return kInvalidArgument;
        }
        self.read(id, |attr| {
            if let Attribute::Binary(value) = attr {
                *data = value.as_ptr().cast();
                *bytes = value.len() as u32;
                true
            } else {
                false
            }
        })
    }
}
struct Point {
    id: u32,
    value: AtomicU64,
}
impl Class for Point {
    type Interfaces = (IParamValueQueue,);
}
impl IParamValueQueueTrait for Point {
    unsafe fn getParameterId(&self) -> u32 {
        self.id
    }
    unsafe fn getPointCount(&self) -> i32 {
        1
    }
    unsafe fn getPoint(&self, index: i32, offset: *mut i32, value: *mut f64) -> tresult {
        if index != 0 || value.is_null() || offset.is_null() {
            return kInvalidArgument;
        }
        *offset = 0;
        *value = f64::from_bits(self.value.load(Ordering::Relaxed));
        kResultOk
    }
    unsafe fn addPoint(&self, _: i32, _: f64, _: *mut i32) -> tresult {
        kNotImplemented
    }
}

struct Parameter {
    id: u32,
    pending: AtomicU64,
    dirty: AtomicBool,
}
pub(crate) struct Handler {
    values: Arc<Vec<Parameter>>,
}
impl Class for Handler {
    type Interfaces = (IComponentHandler,);
}
impl Handler {
    pub fn edit(&self, id: u32, value: f64) -> tresult {
        let Some(param) = self.values.iter().find(|param| param.id == id) else {
            return kInvalidArgument;
        };
        param.pending.store(value.to_bits(), Ordering::Relaxed);
        param.dirty.store(true, Ordering::Release);
        kResultOk
    }
}
impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _: u32) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, id: u32, value: f64) -> tresult {
        self.edit(id, value)
    }
    unsafe fn endEdit(&self, _: u32) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, _: i32) -> tresult {
        kNotImplemented
    }
}

pub(crate) struct Changes {
    values: Arc<Vec<Parameter>>,
    points: Vec<ComWrapper<Point>>,
    active: Mutex<Vec<usize>>,
}
impl Class for Changes {
    type Interfaces = (IParameterChanges,);
}
impl Changes {
    pub fn new(ids: &[u32]) -> (ComWrapper<Handler>, ComWrapper<Self>) {
        let values = Arc::new(
            ids.iter()
                .map(|&id| Parameter {
                    id,
                    pending: AtomicU64::new(0),
                    dirty: AtomicBool::new(false),
                })
                .collect(),
        );
        let changes = Self {
            values: Arc::clone(&values),
            points: ids
                .iter()
                .map(|&id| {
                    ComWrapper::new(Point {
                        id,
                        value: AtomicU64::new(0),
                    })
                })
                .collect(),
            active: Mutex::new(Vec::with_capacity(ids.len())),
        };
        (
            ComWrapper::new(Handler { values }),
            ComWrapper::new(changes),
        )
    }
    pub fn collect(&self) -> bool {
        let mut active = self.active.lock();
        active.clear();
        for (index, value) in self.values.iter().enumerate() {
            if value.dirty.swap(false, Ordering::AcqRel) {
                self.points[index]
                    .value
                    .store(value.pending.load(Ordering::Relaxed), Ordering::Relaxed);
                active.push(index);
            }
        }
        !active.is_empty()
    }
}
impl IParameterChangesTrait for Changes {
    unsafe fn getParameterCount(&self) -> i32 {
        self.active.lock().len() as i32
    }
    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        self.active
            .lock()
            .get(index as usize)
            .and_then(|&index| self.points[index].as_com_ref::<IParamValueQueue>())
            .map_or(std::ptr::null_mut(), |point| point.as_ptr())
    }
    unsafe fn addParameterData(&self, _: *const u32, _: *mut i32) -> *mut IParamValueQueue {
        std::ptr::null_mut()
    }
}

struct Frame(isize);
impl Class for Frame {
    type Interfaces = (IPlugFrame,);
}
impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, rect: *mut ViewRect) -> tresult {
        let (Some(view), Some(size)) = (ComRef::from_raw(view), rect.as_ref()) else {
            return kInvalidArgument;
        };
        crate::window::resize_client(
            self.0 as _,
            size.right.saturating_sub(size.left),
            size.bottom.saturating_sub(size.top),
        );
        view.onSize(rect)
    }
}
pub(crate) fn plug_frame(hwnd: isize) -> ComPtr<IPlugFrame> {
    ComWrapper::new(Frame(hwnd)).to_com_ptr().unwrap()
}
