#[cfg(not(test))]
pub(super) use system::Board;

#[cfg(not(test))]
mod system {
    use object_storage_macos::clipboard;
    #[derive(Default, Clone)]
    pub(crate) struct Board;
    impl Board {
        pub(crate) fn change_count(&self) -> Result<i64, String> {
            clipboard::change_count()
        }
        pub(crate) fn copy_if_current(
            &self,
            text: &str,
            expected: i64,
        ) -> Result<Option<i64>, String> {
            clipboard::copy_if_current(text, expected)
        }
        pub(crate) fn clear_if_current(&self, text: &str, expected: i64) -> Result<bool, String> {
            clipboard::clear_if_current(text, expected)
        }
        pub(crate) fn read_single_image(&self) -> Result<(i64, Vec<u8>), String> {
            clipboard::read_single_image()
        }
    }
}

#[cfg(test)]
pub(super) use isolated::Board;

#[cfg(test)]
mod isolated {
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Contents {
        count: i64,
        text: String,
        writes: usize,
        fail: bool,
        cleanups: usize,
    }
    #[derive(Default, Clone)]
    pub(crate) struct Board(Rc<RefCell<Contents>>);
    impl Board {
        pub(crate) fn snapshot(&self) -> (i64, String, usize) {
            let c = self.0.borrow();
            (c.count, c.text.clone(), c.writes)
        }
        pub(crate) fn replace(&self, text: &str) {
            let mut c = self.0.borrow_mut();
            c.count += 1;
            c.text = text.into();
        }
        pub(crate) fn fail_writes(&self) {
            self.0.borrow_mut().fail = true;
        }
        pub(crate) fn cleanups(&self) -> usize {
            self.0.borrow().cleanups
        }
        pub(crate) fn change_count(&self) -> Result<i64, String> {
            Ok(self.0.borrow().count)
        }
        pub(crate) fn read_single_image(&self) -> Result<(i64, Vec<u8>), String> {
            Err("测试剪贴板中没有图片".into())
        }
        pub(crate) fn copy_if_current(
            &self,
            text: &str,
            expected: i64,
        ) -> Result<Option<i64>, String> {
            let mut c = self.0.borrow_mut();
            if c.fail {
                return Err("无法写入".into());
            }
            if c.count != expected {
                return Ok(None);
            }
            c.count += 1;
            c.text = text.into();
            c.writes += 1;
            Ok(Some(c.count))
        }
        pub(crate) fn clear_if_current(&self, text: &str, expected: i64) -> Result<bool, String> {
            let mut c = self.0.borrow_mut();
            c.cleanups += 1;
            if c.count != expected || c.text != text {
                return Ok(false);
            }
            c.count += 1;
            c.text.clear();
            Ok(true)
        }
    }
}
