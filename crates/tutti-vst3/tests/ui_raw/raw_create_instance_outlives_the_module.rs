use tutti_vst3::{ClassId, InterfaceId, Module, tutti_rt_main_thread::MainThreadMarker};

fn raw_create_instance_outlives_the_module(
    module: Module,
    main: MainThreadMarker,
    class: ClassId,
    iid: InterfaceId,
) {
    let factory = module.factory(main);
    let raw = factory.raw_create_instance(&class, &iid).unwrap();
    drop(module);
    let _ = raw.as_ptr();
}

fn main() {}
