//! Who may see through the camera, and the calls with which they do
//! (ADR-0486). One program at a time has it, and only one that the user
//! typed `camera allow PID` for.
//!
//! - `CAMERA_STATUS` (0, 0, 0): `PRESENT`, `ALLOWED`, `IN_USE`.
//! - `CAMERA_OPEN` (width, height, 0): the largest picture within these sizes,
//!   or its smallest; the answer is width | height << 16. A picture is YUY2.
//! - `CAMERA_READ` (buffer, its length, n): the newest picture if it is not
//!   the `n`th; the answer is its own number, from 1.
//! - `CAMERA_CLOSE` (0, 0, 0).
use crate::app_permissions::{AppPermissions, Permission, PermissionError};
use crate::audio_service::{Error, UserMemory};

pub const SYS_CAMERA_STATUS: u64 = 89;
pub const SYS_CAMERA_OPEN: u64 = 90;
pub const SYS_CAMERA_READ: u64 = 91;
pub const SYS_CAMERA_CLOSE: u64 = 92;
pub const PRESENT: u64 = 1;
pub const ALLOWED: u64 = 2;
pub const IN_USE: u64 = 4;

pub const fn is_camera_call(number: u64) -> bool { matches!(number, SYS_CAMERA_STATUS..=SYS_CAMERA_CLOSE) }

/// The camera that is plugged in, if one is.
pub trait Backend {
    /// Another number for each camera; 0 without one.
    fn generation(&self) -> u64;
    /// Begin, with pictures of about this size: theirs.
    fn open(&mut self, width: u64, height: u64) -> Result<(u16, u16), Error>;
    /// Give the newest picture to `to`, unless it is number `seen`. Its number.
    fn newest(&mut self, seen: u64, to: &mut dyn FnMut(&[u8]) -> Result<(), Error>) -> Result<u64, Error>;
    /// Stop, and keep nothing of what it saw.
    fn close(&mut self);
}

pub struct NoCamera;

impl Backend for NoCamera {
    fn generation(&self) -> u64 { 0 }
    fn open(&mut self, _: u64, _: u64) -> Result<(u16, u16), Error> { Err(Error::NoDevice) }
    fn newest(&mut self, _: u64, _: &mut dyn FnMut(&[u8]) -> Result<(), Error>) -> Result<u64, Error> { Err(Error::NoDevice) }
    fn close(&mut self) {}
}

pub struct Service<const SLOTS: usize> {
    permissions: AppPermissions<SLOTS>,
    /// The program that has it, and which camera.
    user: Option<(u64, u64)>,
}

impl<const SLOTS: usize> Service<SLOTS> {
    pub const fn new() -> Self { Self { permissions: AppPermissions::new(), user: None } }

    /// As the audio service: consent only for images the kernel knows.
    pub fn enroll(&mut self, pid: u64, admitted: &[u8], approved: Option<&'static [u8]>) -> Result<(), PermissionError> {
        self.permissions.enroll(pid)?;
        if let Some(approved) = approved
            && let Err(error) = self.permissions.bind_verified_image(pid, admitted, approved)
        {
            let _ = self.permissions.retire(pid);
            return Err(error);
        }
        Ok(())
    }

    /// The process runs an installed package that may be allowed the camera
    /// (ADR-0536).
    pub fn vouch(&mut self, pid: u64) -> Result<(), PermissionError> {
        self.permissions.vouch(pid, Permission::Camera)
    }

    /// Whether the program may see, or None if the person is to say.
    pub fn decided(&self, pid: u64) -> Option<bool> {
        if self.permissions.allows(pid, Permission::Camera) { return Some(true) }
        (!self.permissions.grantable(pid, Permission::Camera)).then_some(false)
    }

    /// The user's word, which ends what goes on when it is taken back.
    pub fn allow(&mut self, pid: u64, allow: bool, backend: &mut (impl Backend + ?Sized)) -> Result<(), PermissionError> {
        if allow { return self.permissions.grant(pid, Permission::Camera); }
        self.permissions.revoke(pid, Permission::Camera)?;
        self.end(pid, backend);
        Ok(())
    }

    pub fn retire(&mut self, pid: u64, backend: &mut (impl Backend + ?Sized)) {
        self.end(pid, backend);
        let _ = self.permissions.retire(pid);
    }

    fn end(&mut self, pid: u64, backend: &mut (impl Backend + ?Sized)) {
        if self.user(backend) == Some(pid) { self.end_all(backend); }
    }

    /// As before the machine stops.
    pub fn end_all(&mut self, backend: &mut (impl Backend + ?Sized)) {
        if self.user(backend).is_some() { backend.close(); }
        self.user = None;
    }

    /// Who sees through it now; nobody any more once it was pulled out.
    pub fn user(&mut self, backend: &(impl Backend + ?Sized)) -> Option<u64> {
        self.user.take_if(|(_, generation)| *generation != backend.generation());
        self.user.map(|(pid, _)| pid)
    }

    pub fn call(&mut self, pid: u64, number: u64, args: [u64; 3], backend: &mut (impl Backend + ?Sized),
        memory: &mut (impl UserMemory + ?Sized)) -> u64
    {
        self.execute(pid, number, args, backend, memory).unwrap_or_else(|error| (-(error as i64)) as u64)
    }

    fn execute(&mut self, pid: u64, number: u64, [a, b, c]: [u64; 3], backend: &mut (impl Backend + ?Sized),
        memory: &mut (impl UserMemory + ?Sized)) -> Result<u64, Error>
    {
        let had = self.user;
        let user = self.user(backend);
        let present = backend.generation() != 0;
        let allowed = self.permissions.allows(pid, Permission::Camera);
        match (number, [a, b, c]) {
            (SYS_CAMERA_STATUS, [0, 0, 0]) => Ok(if present { PRESENT } else { 0 }
                | if allowed { ALLOWED } else { 0 } | if user.is_some() { IN_USE } else { 0 }),
            (SYS_CAMERA_OPEN | SYS_CAMERA_READ, _) if !allowed => Err(Error::Denied),
            (SYS_CAMERA_OPEN, [_, _, 0]) if a != 0 && b != 0 => {
                if !present { return Err(Error::NoDevice); }
                if user.is_some() { return Err(Error::Busy); }
                let (width, height) = backend.open(a, b)?;
                self.user = Some((pid, backend.generation()));
                Ok(u64::from(width) | u64::from(height) << 16)
            }
            (SYS_CAMERA_READ, _) if user != Some(pid) => {
                Err(if had.is_some_and(|(had, _)| had == pid) || !present { Error::NoDevice } else { Error::BadHandle })
            }
            (SYS_CAMERA_READ, _) => {
                if a.checked_add(b).is_none() { return Err(Error::Invalid); }
                backend.newest(c, &mut |picture| {
                    if (b as usize) < picture.len() { return Err(Error::Invalid); }
                    if memory.write(a, picture) { Ok(()) } else { Err(Error::Fault) }
                })
            }
            (SYS_CAMERA_CLOSE, [0, 0, 0]) => {
                if user != Some(pid) { return Err(Error::BadHandle); }
                self.end_all(backend);
                Ok(0)
            }
            _ => Err(Error::Invalid),
        }
    }
}

impl<const SLOTS: usize> Default for Service<SLOTS> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Camera { generation: u64, open: bool, newest: u64 }
    impl Backend for Camera {
        fn generation(&self) -> u64 { self.generation }
        fn open(&mut self, width: u64, _: u64) -> Result<(u16, u16), Error> {
            assert!(!self.open);
            self.open = true;
            Ok((width as u16, 1))
        }
        fn newest(&mut self, seen: u64, to: &mut dyn FnMut(&[u8]) -> Result<(), Error>) -> Result<u64, Error> {
            assert!(self.open);
            if seen == self.newest { return Err(Error::Again); }
            to(&[7; 4]).map(|()| self.newest)
        }
        fn close(&mut self) {
            assert!(self.open);
            self.open = false;
        }
    }
    struct Memory([u8; 8]);
    impl UserMemory for Memory {
        fn read(&mut self, _: u64, _: &mut [u8]) -> bool { false }
        fn write(&mut self, at: u64, from: &[u8]) -> bool {
            at == 4096 && { self.0[..from.len()].copy_from_slice(from); true }
        }
    }
    static IMAGE: [u8; 4] = *b"view";

    fn error(error: Error) -> u64 { (-(error as i64)) as u64 }

    #[test]
    fn only_who_was_allowed_sees_and_one_at_a_time() {
        let (mut service, mut camera, mut memory) = (Service::<4>::new(), Camera { generation: 3, open: false, newest: 1 }, Memory([0; 8]));
        for pid in [1, 2] { service.enroll(pid, &IMAGE, Some(&IMAGE)).unwrap(); }
        service.enroll(3, b"mine", None).unwrap();
        assert!(service.enroll(4, b"mine", Some(&IMAGE)).is_err());
        assert!(service.allow(3, true, &mut camera).is_err());
        let mut call = |service: &mut Service<4>, camera: &mut Camera, pid, number, args| service.call(pid, number, args, camera, &mut memory);
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_OPEN, [2, 1, 0]), error(Error::Denied));
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_READ, [0; 3]), error(Error::Denied));
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_STATUS, [0; 3]), PRESENT);
        for pid in [1, 2] { service.allow(pid, true, &mut camera).unwrap(); }
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_READ, [4096, 8, 0]), error(Error::BadHandle));
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_OPEN, [0, 1, 0]), error(Error::Invalid));
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_OPEN, [2, 1, 0]), 2 | 1 << 16);
        assert_eq!(call(&mut service, &mut camera, 2, SYS_CAMERA_OPEN, [2, 1, 0]), error(Error::Busy));
        assert_eq!(call(&mut service, &mut camera, 2, SYS_CAMERA_READ, [4096, 8, 0]), error(Error::BadHandle));
        assert_eq!(call(&mut service, &mut camera, 2, SYS_CAMERA_CLOSE, [0; 3]), error(Error::BadHandle));
        assert_eq!(call(&mut service, &mut camera, 2, SYS_CAMERA_STATUS, [0; 3]), PRESENT | ALLOWED | IN_USE);
        for (args, answer) in [([4096, 3, 0], error(Error::Invalid)), ([8192, 8, 0], error(Error::Fault)),
            ([u64::MAX, 8, 0], error(Error::Invalid)), ([4096, 8, 0], 1), ([4096, 8, 1], error(Error::Again))]
        {
            assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_READ, args), answer);
        }
        // Taken back, given again, and then the program ends.
        service.allow(1, false, &mut camera).unwrap();
        assert!(!camera.open);
        assert_eq!(call(&mut service, &mut camera, 1, SYS_CAMERA_READ, [4096, 8, 0]), error(Error::Denied));
        assert_eq!(call(&mut service, &mut camera, 2, SYS_CAMERA_OPEN, [2, 1, 0]), 2 | 1 << 16);
        service.retire(1, &mut camera);
        assert!(camera.open);
        service.retire(2, &mut camera);
        assert!(!camera.open);
        assert_eq!(call(&mut service, &mut camera, 2, SYS_CAMERA_OPEN, [2, 1, 0]), error(Error::Denied));
        assert_eq!(memory.0, [7, 7, 7, 7, 0, 0, 0, 0]);
    }

    #[test]
    fn a_camera_that_was_pulled_out_is_nobodys() {
        let (mut service, mut camera, mut memory) = (Service::<4>::new(), Camera { generation: 3, open: false, newest: 1 }, Memory([0; 8]));
        service.enroll(1, &IMAGE, Some(&IMAGE)).unwrap();
        service.allow(1, true, &mut camera).unwrap();
        assert_ne!(service.call(1, SYS_CAMERA_OPEN, [2, 1, 0], &mut camera, &mut memory), 0);
        // Its driver closed it: closing again would be the next one's.
        (camera.generation, camera.open) = (4, false);
        assert_eq!(service.call(1, SYS_CAMERA_READ, [4096, 8, 0], &mut camera, &mut memory), error(Error::NoDevice));
        assert_eq!(service.call(1, SYS_CAMERA_CLOSE, [0; 3], &mut camera, &mut memory), error(Error::BadHandle));
        service.end_all(&mut camera);
        assert_eq!(service.call(1, SYS_CAMERA_OPEN, [2, 1, 0], &mut NoCamera, &mut memory), error(Error::NoDevice));
    }
}
