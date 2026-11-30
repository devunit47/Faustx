use std::{marker::PhantomData, rc::Rc};

use windows::{
    Win32::System::Com::{COINIT, CoInitializeEx, CoUninitialize},
    core::Result,
};

pub(crate) struct ComApartment(PhantomData<Rc<()>>);

impl ComApartment {
    pub(crate) fn initialize(mode: COINIT) -> Result<Self> {
        // SAFETY: The reserved argument is null. This guard balances each successful call.
        unsafe { CoInitializeEx(None, mode).ok()? };
        Ok(Self(PhantomData))
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: The guard lives on the thread that initialized the apartment.
        unsafe { CoUninitialize() };
    }
}
