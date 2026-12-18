use std::ops::Deref;
use std::path::Path;
use std::rc::Rc;

use orbist_desktop::live::Home;
use orbist_engine::execution::Programs;
use orbist_fleet::Coordinator;
use orbist_headless::testing::Embedded;

pub struct Served {
    home: Rc<Home>,
    pub service: Embedded,
}

impl Served {
    pub fn new(folder: &Path, programs: Programs) -> Self {
        let folder = folder.join("home");
        let service = Embedded::start(&folder, programs).expect("a service");
        let home = Home::connect(&folder, &folder).expect("a home in a temporary folder");
        home.settle();
        Self { home, service }
    }

    #[cfg(target_os = "linux")]
    #[allow(dead_code)]
    pub fn before_sleep(&self) {
        assert!(self.service.before_sleep());
        self.home.settle();
    }

    pub fn seed<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Coordinator) -> T + Send + 'static,
    ) -> T {
        let done = self.service.run(job).expect("the service answers");
        self.home.settle();
        done
    }
}

impl Deref for Served {
    type Target = Rc<Home>;

    fn deref(&self) -> &Rc<Home> {
        &self.home
    }
}
