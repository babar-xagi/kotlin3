use super::*;

pub(super) struct JavaClass {
    pub meta: ClassMeta,
    pub static_fields: Vec<FieldSig>,
    pub static_methods: Vec<MethodSig>,
}

enum Constant {
    Text(String),
    Class(u16),
    Other,
}

struct Reader<'a> {
    data: &'a [u8],
    constants: Vec<Constant>,
}

impl Reader<'_> {
    fn read(&mut self, size: usize) -> Option<&[u8]> {
        let (value, remaining) = self.data.split_at_checked(size)?;
        self.data = remaining;
        Some(value)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.read(1)?[0])
    }

    fn word(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.read(2)?.try_into().ok()?))
    }

    fn dword(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.read(4)?.try_into().ok()?))
    }

    fn text(&self, index: u16) -> Option<&str> {
        match self.constants.get(usize::from(index))? {
            Constant::Text(value) => Some(value),
            _ => None,
        }
    }

    fn class(&self, index: u16) -> Option<String> {
        let Constant::Class(name) = self.constants.get(usize::from(index))? else {
            return None;
        };
        self.text(*name).map(str::to_owned)
    }

    fn read_constants(&mut self) -> Option<()> {
        let size = usize::from(self.word()?);
        self.constants.push(Constant::Other);
        while self.constants.len() < size {
            let tag = self.byte()?;
            let constant = match tag {
                1 => {
                    let length = usize::from(self.word()?);
                    Constant::Text(decode_modified_utf8(self.read(length)?)?)
                }
                7 => Constant::Class(self.word()?),
                8 | 16 | 19 | 20 => {
                    self.read(2)?;
                    Constant::Other
                }
                3 | 4 | 9..=12 | 17 | 18 => {
                    self.read(4)?;
                    Constant::Other
                }
                5 | 6 => {
                    self.read(8)?;
                    self.constants.push(Constant::Other);
                    Constant::Other
                }
                15 => {
                    self.read(3)?;
                    Constant::Other
                }
                _ => return None,
            };
            self.constants.push(constant);
        }
        (self.constants.len() == size).then_some(())
    }

    fn attributes(&mut self) -> Option<()> {
        for _ in 0..self.word()? {
            self.word()?;
            let size = usize::try_from(self.dword()?).ok()?;
            self.read(size)?;
        }
        Some(())
    }

    fn member(&mut self) -> Option<(u16, String, String)> {
        let flags = self.word()?;
        let name = self.word()?;
        let descriptor = self.word()?;
        self.attributes()?;
        Some((
            flags,
            self.text(name)?.to_owned(),
            self.text(descriptor)?.to_owned(),
        ))
    }
}

fn decode_modified_utf8(bytes: &[u8]) -> Option<String> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_owned());
    }
    let mut units = Vec::new();
    let mut bytes = bytes.iter().copied();
    while let Some(first) = bytes.next() {
        let tail = |byte: u8| (byte & 0xc0 == 0x80).then_some(u16::from(byte & 0x3f));
        let value = match first {
            0..=0x7f => u16::from(first),
            0xc0..=0xdf => (u16::from(first & 0x1f) << 6) | tail(bytes.next()?)?,
            0xe0..=0xef => {
                (u16::from(first & 0x0f) << 12) | (tail(bytes.next()?)? << 6) | tail(bytes.next()?)?
            }
            _ => return None,
        };
        units.push(value);
    }
    Some(String::from_utf16_lossy(&units))
}

fn descriptor_type(cursor: &mut &str) -> Option<TypeInfo> {
    let input = *cursor;
    let arrays = input.bytes().take_while(|&byte| byte == b'[').count();
    let element = input.get(arrays..)?;
    let (value, size) = match *element.as_bytes().first()? {
        b'L' => {
            let end = element.find(';')?;
            (TypeInfo::reference(element.get(1..end)?), end + 1)
        }
        byte => {
            let kind = match byte {
                b'V' if arrays == 0 => JvmType::Void,
                b'Z' => JvmType::Boolean,
                b'B' => JvmType::Byte,
                b'C' => JvmType::Char,
                b'S' => JvmType::Short,
                b'I' => JvmType::Int,
                b'J' => JvmType::Long,
                b'F' => JvmType::Float,
                b'D' => JvmType::Double,
                _ => return None,
            };
            (TypeInfo::primitive(kind, element.get(..1)?), 1)
        }
    };
    let length = arrays + size;
    *cursor = input.get(length..)?;
    if arrays == 0 {
        return Some(value);
    }
    let mut array = TypeInfo::array_of(if arrays == 1 { value.jvm } else { JvmType::Ref });
    array.desc = input.get(..length)?.to_owned();
    Some(array)
}

fn method_signature(owner: &str, flags: u16, name: String, desc: String) -> Option<MethodSig> {
    let mut remaining = desc.strip_prefix('(')?;
    let mut params = Vec::new();
    while !remaining.starts_with(')') {
        let param = descriptor_type(&mut remaining)?;
        if param.jvm == JvmType::Void {
            return None;
        }
        params.push(param);
    }
    remaining = remaining.strip_prefix(')')?;
    let ret = descriptor_type(&mut remaining)?;
    if !remaining.is_empty() {
        return None;
    }
    let len = params.len();
    Some(MethodSig {
        name,
        desc,
        params,
        param_names: (0..len).map(|index| format!("arg{index}")).collect(),
        param_defaults: vec![None; len],
        linked_defaults: None,
        reflected_parameters: Vec::new(),
        vararg_idx: (flags & ACC_VARARGS != 0)
            .then(|| len.checked_sub(1))
            .flatten(),
        ret,
        has_receiver: false,
        is_static: flags & ACC_STATIC != 0,
        is_abstract: flags & ACC_ABSTRACT != 0,
        owner_internal: Some(owner.to_owned()),
    })
}

pub(super) fn read_java_class(data: &[u8]) -> Option<JavaClass> {
    let mut reader = Reader {
        data,
        constants: Vec::new(),
    };
    if reader.dword()? != 0xcafe_babe {
        return None;
    }
    reader.read(4)?;
    reader.read_constants()?;
    let access = reader.word()?;
    let this = reader.word()?;
    let parent = reader.word()?;
    let internal_name = reader.class(this)?;
    let name = internal_name.rsplit('/').next()?.to_owned();
    let is_interface = access & ACC_INTERFACE != 0;
    let kind = if access & 0x2000 != 0 {
        ClassKind::AnnotationClass
    } else if access & 0x4000 != 0 {
        ClassKind::EnumClass
    } else if is_interface {
        ClassKind::Interface
    } else {
        ClassKind::Class
    };
    let interfaces = (0..reader.word()?)
        .map(|_| {
            let index = reader.word()?;
            reader.class(index)
        })
        .collect::<Option<Vec<_>>>()?;

    let mut fields = Vec::new();
    let mut static_fields = Vec::new();
    let mut enum_entries = Vec::new();
    for _ in 0..reader.word()? {
        let (flags, name, desc) = reader.member()?;
        if flags & (ACC_PRIVATE | ACC_SYNTHETIC) != 0 {
            continue;
        }
        let mut remaining = desc.as_str();
        let field = FieldSig {
            owner_internal: Some(internal_name.clone()),
            extension_receiver: None,
            name: name.clone(),
            info: descriptor_type(&mut remaining)?,
            has_getter: false,
            has_setter: false,
        };
        if flags & ACC_STATIC != 0 {
            if flags & 0x4000 != 0 {
                enum_entries.push(name);
            }
            static_fields.push(field);
        } else {
            fields.push(field);
        }
    }
    let mut methods: FastMap<String, Vec<MethodSig>> = FastMap::default();
    let mut static_methods = Vec::new();
    let mut constructors = Vec::new();
    for _ in 0..reader.word()? {
        let (flags, name, desc) = reader.member()?;
        if flags & (ACC_PRIVATE | ACC_SYNTHETIC | ACC_BRIDGE) != 0 || name == "<clinit>" {
            continue;
        }
        let method = method_signature(&internal_name, flags, name, desc)?;
        if method.name == "<init>" {
            constructors.push(method);
        } else if method.is_static {
            static_methods.push(method);
        } else {
            methods.entry(method.name.clone()).or_default().push(method);
        }
    }
    reader.attributes()?;
    // The normal Kotlin constructor emitter already supports secondary overloads.
    constructors.sort_by_key(|ctor| ctor.params.len());
    let mut constructors = constructors.into_iter();
    let primary = constructors.next();
    let ctor_params = primary
        .as_ref()
        .map(|method| {
            method
                .param_names
                .iter()
                .zip(&method.params)
                .map(|(name, info)| FieldSig {
                    owner_internal: None,
                    extension_receiver: None,
                    name: name.clone(),
                    info: info.clone(),
                    has_getter: false,
                    has_setter: false,
                })
                .collect()
        })
        .unwrap_or_default();
    Some(JavaClass {
        meta: ClassMeta {
            name,
            internal_name,
            kind,
            is_interface,
            is_data: false,
            is_abstract: access & ACC_ABSTRACT != 0,
            super_internal: reader
                .class(parent)
                .unwrap_or_else(|| "java/lang/Object".into()),
            super_name: None,
            interfaces,
            ctor_desc: primary
                .as_ref()
                .map_or_else(|| "()V".into(), |method| method.desc.clone()),
            ctor_params,
            ctor_defaults: primary
                .as_ref()
                .map(|method| method.param_defaults.clone())
                .unwrap_or_default(),
            linked_ctor_defaults: None,
            ctor_vararg_idx: primary.and_then(|method| method.vararg_idx),
            secondary_ctors: constructors
                .map(|method| {
                    (
                        method.desc,
                        method.params,
                        method.param_names,
                        method.param_defaults,
                    )
                })
                .collect(),
            fields,
            methods,
            enum_entries,
            companion_internal: None,
            companion_name: None,
            decl_id: None,
        },
        static_fields,
        static_methods,
    })
}
