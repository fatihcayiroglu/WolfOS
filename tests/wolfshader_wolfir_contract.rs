//! WolfShader (the Rust SDK) and WolfIR (the kernel) agree (ADR-0359):
//! what the compiler makes, the kernel's check takes and runs as written.
#[path = "../user/sdk/rust/wolfshader.rs"]
mod wolfshader;
#[path = "../kernel/src/wolfir.rs"]
mod wolfir;

const NONE: [wolfir::Texture<'static>; wolfir::TEXTURES] =
    [wolfir::Texture { width: 0, height: 0, texels: &[] }; wolfir::TEXTURES];

#[test]
fn compiled_programs_pass_the_kernels_check_and_compute_as_written() {
    let program = wolfshader::compile("r0 = in r\nr1 = 128\nr0 = mul r0 r1\nr2 = in u\nr3 = 255\nr3 = sub r3 r2\nout r0 r2 r3")
        .unwrap();
    assert_eq!(wolfir::check(program.as_bytes()), Ok(7));
    let mut fragment = wolfir::Fragment::default();
    fragment.inputs[wolfir::IN_R as usize] = 200;
    fragment.inputs[wolfir::IN_U as usize] = 55;
    assert_eq!(wolfir::run(program.as_bytes(), &fragment, &NONE), 100 << 16 | 55 << 8 | 200);
}

#[test]
fn every_statement_the_compiler_takes_the_kernel_takes() {
    for statement in [
        "r7 = in z", "r0 = -32768", "r1 = 32767", "r2 = add r0 r7", "r3 = sub r1 r2", "r4 = mul r3 r3",
        "r5 = min r4 r0", "r6 = max r6 r6", "r0 = tex 3 r6", "r1 = chan r0 b",
    ] {
        let program = wolfshader::compile(&format!("{statement}\nout r0 r1 r2")).unwrap();
        assert_eq!(wolfir::check(program.as_bytes()), Ok(2), "{statement}");
    }
}

#[test]
fn each_input_the_compiler_names_is_the_kernels_input_of_that_name() {
    let inputs = [
        ("r", wolfir::IN_R), ("g", wolfir::IN_G), ("b", wolfir::IN_B), ("a", wolfir::IN_A), ("u", wolfir::IN_U),
        ("v", wolfir::IN_V), ("x", wolfir::IN_X), ("y", wolfir::IN_Y), ("z", wolfir::IN_Z),
    ];
    assert_eq!(inputs.len(), wolfir::INPUTS);
    let mut fragment = wolfir::Fragment::default();
    for (index, input) in fragment.inputs.iter_mut().enumerate() {
        *input = 10 + index as i32;
    }
    for (name, index) in inputs {
        let program = wolfshader::compile(&format!("r0 = in {name}\nr1 = 256\nr0 = mul r0 r1\nout r0 r0 r0")).unwrap();
        assert_eq!(wolfir::run(program.as_bytes(), &fragment, &NONE) & 0xff, 10 + u32::from(index), "{name}");
    }
}
