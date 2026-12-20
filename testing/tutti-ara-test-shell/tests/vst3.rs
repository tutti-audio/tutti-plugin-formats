//! The VST 3 shell, loaded by `tutti-vst3` as a host would: its two classes, the ARA entry point of its
//! component and what the C99 plug-in logs.
#![allow(
    unsafe_code,
    reason = "calls through raw COM pointers and the shell's doors"
)]

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};

use libloading::Library;
use tutti_ara_sys::{
    ARADocumentControllerRef, ARAFactory, IMainFactory_iid, IPlugInEntryPoint_iid,
    IPlugInEntryPoint2_iid, kARAMainFactoryClass,
};
use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3::factory::{Category, ClassInfo};
use tutti_vst3::host::Host;
use tutti_vst3::id::InterfaceId;
use tutti_vst3::module::Module;

fn marker() -> MainThreadMarker {
    // SAFETY: a test is the host's main thread.
    unsafe { MainThreadMarker::new_unchecked() }
}

fn binary_in(bundle: &Path, name: &str) -> PathBuf {
    let contents = bundle.join("Contents");
    if cfg!(target_os = "macos") {
        contents.join("MacOS").join(name)
    } else if cfg!(windows) {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64-win"
        } else {
            "x86_64-win"
        };
        contents.join(arch).join(format!("{name}.vst3"))
    } else {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64-linux"
        } else {
            "x86_64-linux"
        };
        contents.join(arch).join(format!("{name}.so"))
    }
}

fn built_library() -> PathBuf {
    let exe = std::env::current_exe().expect("the test executable's path");
    let name = format!(
        "{}tutti_ara_test_shell{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{name} is not above {}: `cargo build -p tutti-ara-test-shell` first",
                exe.display()
            )
        })
}

const BUNDLE: &str = "AraShell";

/// The shell's library in a bundle of its own, loaded a second time for the `ara_shell_*` doors (one path is
/// one image).
struct Shell {
    bundle: PathBuf,
    library: Library,
}

impl Shell {
    fn new() -> Shell {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("ara-shell-vst3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bundle = dir.join(format!("{BUNDLE}.vst3"));
        let binary = binary_in(&bundle, BUNDLE);
        std::fs::create_dir_all(binary.parent().expect("a directory")).expect("a bundle directory");
        #[cfg(target_os = "macos")]
        std::fs::write(
            bundle.join("Contents").join("Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
                 <key>CFBundleExecutable</key><string>{BUNDLE}</string>\n\
                 <key>CFBundleIdentifier</key><string>invalid.tutti.ara-shell</string>\n\
                 <key>CFBundlePackageType</key><string>BNDL</string>\n</dict></plist>\n"
            ),
        )
        .expect("an Info.plist");
        std::fs::copy(built_library(), &binary).expect("copy the shell");
        // SAFETY: loading the shell runs no initializer of its own.
        let library = unsafe { Library::new(&binary) }.expect("load the copy");
        let shell = Shell { bundle, library };
        shell.reset();
        shell
    }

    fn door<T: Copy>(&self, name: &[u8]) -> T {
        // SAFETY: every caller names one of the shell's `ara_shell_*` doors and gives its exact type.
        unsafe { *self.library.get::<T>(name).expect("a door") }
    }

    fn reset(&self) {
        self.door::<extern "C" fn()>(b"ara_shell_reset\0")();
    }

    fn set_mode(&self, mode: i32) {
        self.door::<extern "C" fn(i32)>(b"ara_shell_set_vst3_mode\0")(mode);
    }

    fn open(&self) -> Module {
        Module::open(marker(), &self.bundle).expect("open the bundle")
    }

    /// The plug-in's log, oldest first.
    fn log(&self) -> Vec<String> {
        let len = self.door::<extern "C" fn() -> usize>(b"ara_shell_log_len\0")();
        let line = self.door::<extern "C" fn(usize) -> *const c_char>(b"ara_shell_log_line\0");
        (0..len)
            .map(|i| {
                // SAFETY: a line below `len` is a NUL-terminated string the plug-in owns.
                unsafe { CStr::from_ptr(line(i)) }
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    fn clear_log(&self) {
        self.door::<extern "C" fn()>(b"ara_shell_log_clear\0")();
    }
}

fn host() -> Host {
    Host::new(marker(), "ara-shell-tests").expect("a host")
}

fn iid(words: [u32; 4]) -> InterfaceId {
    InterfaceId::from_inline_uid(words[0], words[1], words[2], words[3])
}

fn classes(module: &Module) -> Vec<ClassInfo> {
    module
        .factory(marker())
        .class_infos()
        .expect("the classes")
        .map(|c| c.expect("a class"))
        .collect()
}

#[test]
fn the_factory_lists_the_audio_class_and_the_main_factory_class() {
    let shell = Shell::new();
    let module = shell.open();
    let classes = classes(&module);
    assert_eq!(classes.len(), 2);
    assert_eq!(classes[0].category, Category::AudioEffect);
    assert_eq!(classes[0].name, "Test Plug-In");
    assert_eq!(classes[0].sub_categories_text(), "Fx|OnlyARA");
    assert_eq!(
        classes[1].category,
        Category::Other(kARAMainFactoryClass.to_str().unwrap().to_owned())
    );
    assert_eq!(classes[1].category.to_string(), "ARA Main Factory Class");
    assert_eq!(classes[1].name, "Test Plug-In");
    assert_ne!(classes[0].id, classes[1].id);
}

#[test]
fn mode_2_renames_the_audio_class() {
    let shell = Shell::new();
    shell.set_mode(2);
    let module = shell.open();
    let classes = classes(&module);
    assert_eq!(classes[0].name, "Other Name");
    assert_eq!(classes[1].name, "Test Plug-In");
}

type GetFactory = unsafe extern "system" fn(*mut c_void) -> *const ARAFactory;

/// `getFactory` of an object whose table is `FUnknown`'s three methods and then `getFactory`.
unsafe fn get_factory(object: *mut c_void) -> *const ARAFactory {
    // SAFETY: the caller's object is a COM object with `getFactory` as its first own method.
    unsafe {
        let vtbl = *(object as *const *const *const c_void);
        let f: GetFactory = std::mem::transmute(*vtbl.add(3));
        f(object)
    }
}

unsafe fn factory_id(factory: *const ARAFactory) -> String {
    // SAFETY: the shell answers the C plug-in's static factory.
    unsafe { CStr::from_ptr((*factory).factoryID) }
        .to_str()
        .unwrap()
        .to_owned()
}

#[test]
fn the_main_factory_object_answers_the_plug_ins_factory() {
    let shell = Shell::new();
    let module = shell.open();
    let id = classes(&module)[1].id;
    let factory = module.factory(marker());
    let main = factory
        .raw_create_instance(&id, &iid(IMainFactory_iid))
        .expect("an IMainFactory");
    // SAFETY: `main` is an `IMainFactory`, whose first method is `getFactory`.
    let name = unsafe { factory_id(get_factory(main.as_ptr())) };
    assert_eq!(name, "org.example.ara-test.factory.v1");
    // The audio class is no IMainFactory.
    let audio = classes(&module)[0].id;
    assert!(
        factory
            .raw_create_instance(&audio, &iid(IMainFactory_iid))
            .is_err()
    );
}

type Bind =
    unsafe extern "system" fn(*mut c_void, ARADocumentControllerRef, i32, i32) -> *const c_void;

#[test]
fn the_component_binds_through_its_ara_entry_point_2() {
    let shell = Shell::new();
    let module = shell.open();
    let id = classes(&module)[0].id;
    let mut plugin = module
        .factory(marker())
        .create_plugin(&id, &host(), None)
        .expect("a plug-in");
    {
        let entry = plugin
            .raw_component_interface(&iid(IPlugInEntryPoint_iid))
            .expect("IPlugInEntryPoint");
        assert_eq!(
            // SAFETY: an `IPlugInEntryPoint`'s first method is `getFactory`.
            unsafe { factory_id(get_factory(entry.as_ptr())) },
            "org.example.ara-test.factory.v1"
        );
    }
    shell.clear_log();
    let entry = plugin
        .raw_component_interface(&iid(IPlugInEntryPoint2_iid))
        .expect("IPlugInEntryPoint2");
    // SAFETY: an `IPlugInEntryPoint2`'s first method is `bindToDocumentControllerWithRoles`.
    let extension = unsafe {
        let vtbl = *(entry.as_ptr() as *const *const *const c_void);
        let bind: Bind = std::mem::transmute(*vtbl.add(3));
        bind(entry.as_ptr(), 0xd0c as ARADocumentControllerRef, 7, 1)
    };
    assert!(!extension.is_null());
    assert_eq!(
        shell
            .log()
            .iter()
            .filter(|l| l.contains("bind controller=0xd0c known=7 assigned=1"))
            .count(),
        1,
        "{:?}",
        shell.log()
    );
}

#[test]
fn the_deprecated_bind_knows_no_roles() {
    let shell = Shell::new();
    let module = shell.open();
    let id = classes(&module)[0].id;
    let mut plugin = module
        .factory(marker())
        .create_plugin(&id, &host(), None)
        .expect("a plug-in");
    shell.clear_log();
    let entry = plugin
        .raw_component_interface(&iid(IPlugInEntryPoint_iid))
        .expect("IPlugInEntryPoint");
    // SAFETY: the deprecated `bindToDocumentController` is the second own method.
    unsafe {
        let vtbl = *(entry.as_ptr() as *const *const *const c_void);
        let bind: unsafe extern "system" fn(
            *mut c_void,
            ARADocumentControllerRef,
        ) -> *const c_void = std::mem::transmute(*vtbl.add(4));
        bind(entry.as_ptr(), 0xd0c as ARADocumentControllerRef);
    }
    assert_eq!(
        shell
            .log()
            .iter()
            .filter(|l| l.contains("bind controller=0xd0c known=0 assigned=0"))
            .count(),
        1,
        "{:?}",
        shell.log()
    );
}

#[test]
fn mode_1_has_no_entry_point_2_and_mode_3_no_entry_point() {
    let shell = Shell::new();
    let module = shell.open();
    let id = classes(&module)[0].id;
    shell.set_mode(1);
    {
        let mut plugin = module
            .factory(marker())
            .create_plugin(&id, &host(), None)
            .expect("a plug-in");
        assert!(
            plugin
                .raw_component_interface(&iid(IPlugInEntryPoint_iid))
                .is_some()
        );
        assert!(
            plugin
                .raw_component_interface(&iid(IPlugInEntryPoint2_iid))
                .is_none()
        );
    }
    shell.set_mode(3);
    let mut plugin = module
        .factory(marker())
        .create_plugin(&id, &host(), None)
        .expect("a plug-in");
    assert!(
        plugin
            .raw_component_interface(&iid(IPlugInEntryPoint_iid))
            .is_none()
    );
    assert!(
        plugin
            .raw_component_interface(&iid(IPlugInEntryPoint2_iid))
            .is_none()
    );
}

#[test]
fn the_plug_in_and_the_module_say_when_they_end() {
    let shell = Shell::new();
    let module = shell.open();
    let id = classes(&module)[0].id;
    let plugin = module
        .factory(marker())
        .create_plugin(&id, &host(), None)
        .expect("a plug-in");
    shell.clear_log();
    assert!(!shell.log().iter().any(|l| l.contains("vst3")));
    drop(plugin);
    assert_eq!(shell.log(), ["note vst3 plugin destroyed"]);
    drop(module);
    assert_eq!(
        shell.log(),
        ["note vst3 plugin destroyed", "note vst3 module exit"]
    );
}
