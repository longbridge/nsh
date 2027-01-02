//! `TextEncoder` and `TextDecoder` (Encoding Standard). Decoding knows
//! UTF-8, UTF-16LE / BE and windows-1252 (the labels of latin1 and ASCII
//! too); streaming decodes keep a sequence cut between chunks.

use nsh_core::web_body::{Decoder, Encoding, Malformed};

use super::{
    Class, Key, Object, Spec, data, instance,
    js::{self, Ctx, R, Raw, V, native, trace},
};

trace!(Decoder {});

impl Object for Decoder {}

/// `TextEncoder` has no state.
struct Encoder;

trace!(Encoder {});

impl Object for Encoder {}

native!(
    fn encoder_constructor(cx, this, args) {
        instance(cx, this, Class::TextEncoder, Encoder)
    }
);

native!(
    fn encoder_encoding(cx, this, args) {
        data::<Encoder>(cx, this, "TextEncoder")?;
        js::string(cx, "utf-8")
    }
);

native!(
    fn encoder_encode(cx, this, args) {
        data::<Encoder>(cx, this, "TextEncoder")?;
        let s = js::opt_string(cx, args.get(0))?.unwrap_or_default();
        js::uint8_array(cx, s.as_bytes())
    }
);

native!(
    fn encoder_encode_into(cx, this, args) {
        data::<Encoder>(cx, this, "TextEncoder")?;
        let s = js::to_string(cx, args.get(0))?;
        let dest = args.get(1);
        // Bindgen types C enums as `u32`, but as `i32` with MSVC, where the
        // cast does nothing.
        #[allow(clippy::unnecessary_cast)]
        // SAFETY: a typed array's kind, read inline.
        if unsafe { rquickjs::qjs::JS_GetTypedArrayType(dest) }
            != rquickjs::qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8 as i32
        {
            return Err(js::type_error(cx, "encodeInto needs a Uint8Array"));
        }
        // SAFETY: written before any JS runs.
        let out = unsafe { js::bytes_mut(cx, dest) }.unwrap_or_default();
        let (mut read, mut written) = (0usize, 0usize);
        for ch in s.chars() {
            let n = ch.len_utf8();
            if written + n > out.len() {
                break;
            }
            ch.encode_utf8(&mut out[written..written + n]);
            written += n;
            read += ch.len_utf16();
        }
        let r = js::new_object(cx)?;
        js::define(cx, r.raw(), "read", V::num(read as f64), true)?;
        js::define(cx, r.raw(), "written", V::num(written as f64), true)?;
        Ok(r)
    }
);

/// The encoding, `fatal` and `ignoreBOM` of a decoder's arguments.
pub(crate) fn decoder_options(cx: Ctx, label: Raw, options: Raw) -> R<Decoder> {
    let label = js::opt_string(cx, label)?.unwrap_or_else(|| "utf-8".to_owned());
    let encoding = Encoding::from_label(&label).ok_or_else(|| {
        js::range_error(cx, &format!("The encoding \"{label}\" is not supported"))
    })?;
    let (fatal, ignore_bom) = if js::is_object(options) {
        let f = js::get(cx, options, "fatal")?;
        let i = js::get(cx, options, "ignoreBOM")?;
        (js::to_bool(cx, f.raw()), js::to_bool(cx, i.raw()))
    } else if js::is_nullish(options) {
        (false, false)
    } else {
        return Err(js::type_error(cx, "TextDecoder options must be an object"));
    };
    Ok(Decoder::new(encoding, fatal, ignore_bom))
}

native!(
    fn decoder_constructor(cx, this, args) {
        let d = decoder_options(cx, args.get(0), args.get(1))?;
        instance(cx, this, Class::TextDecoder, d)
    }
);

fn decoder<'a>(cx: Ctx, v: Raw) -> R<std::cell::RefMut<'a, Decoder>> {
    data::<Decoder>(cx, v, "TextDecoder")
}

native!(
    fn decoder_encoding(cx, this, args) {
        let name = decoder(cx, this)?.encoding.name();
        js::string(cx, name)
    }
);

native!(
    fn decoder_fatal(cx, this, args) {
        Ok(V::bool(decoder(cx, this)?.fatal))
    }
);

native!(
    fn decoder_ignore_bom(cx, this, args) {
        Ok(V::bool(decoder(cx, this)?.ignore_bom))
    }
);

native!(
    fn decoder_decode(cx, this, args) {
        let options = args.get(1);
        let stream = if js::is_object(options) {
            let s = js::get(cx, options, "stream")?;
            js::to_bool(cx, s.raw())
        } else {
            false
        };
        let input = args.get(0);
        // Read before borrowing the decoder (a getter may run JS).
        let bytes = if js::is_undefined(input) {
            Vec::new()
        } else {
            js::buffer_source(cx, input)?.ok_or_else(|| {
                js::type_error(cx, "The provided value is not an ArrayBuffer or ArrayBufferView")
            })?
        };
        let decoded = decoder(cx, this)?.decode(&bytes, stream);
        match decoded {
            Ok(s) => js::string(cx, &s),
            Err(Malformed) => Err(js::type_error(cx, "The encoded data was not valid")),
        }
    }
);

pub(crate) const SPECS: &[Spec] = &[
    Spec {
        class: Class::TextEncoder,
        name: c"TextEncoder",
        parent: None,
        constructor: Some((encoder_constructor, 0)),
        methods: &[
            (Key::Name(c"encode"), encoder_encode, 0),
            (Key::Name(c"encodeInto"), encoder_encode_into, 2),
        ],
        accessors: &[(c"encoding", encoder_encoding, None)],
        statics: &[],
        constants: &[],
        global: true,
        ts: crate::web::ClassTs {
            doc: "",
            head: "",
            members: r#"readonly encoding: "utf-8";
encode(input?: string): Uint8Array;
encodeInto(source: string, destination: Uint8Array): { read: number; written: number };"#,
        }
        .declared(),
    },
    Spec {
        class: Class::TextDecoder,
        name: c"TextDecoder",
        parent: None,
        constructor: Some((decoder_constructor, 0)),
        methods: &[(Key::Name(c"decode"), decoder_decode, 0)],
        accessors: &[
            (c"encoding", decoder_encoding, None),
            (c"fatal", decoder_fatal, None),
            (c"ignoreBOM", decoder_ignore_bom, None),
        ],
        statics: &[],
        constants: &[],
        global: true,
        ts: crate::web::ClassTs {
            doc: "UTF-8, UTF-16LE / BE and windows-1252 (with the labels of latin1 and ASCII).",
            head: "",
            members: r#"constructor(label?: string, options?: { fatal?: boolean; ignoreBOM?: boolean });
readonly encoding: string;
readonly fatal: boolean;
readonly ignoreBOM: boolean;
decode(input?: BufferSource, options?: { stream?: boolean }): string;"#,
        }
        .declared(),
    },
];

/// The TypeScript types of this file's classes (`globals.d.ts`).
pub(crate) const TYPES: &str = r#"type BufferSource = ArrayBuffer | ArrayBufferView;
"#;
