use k3_syntax::fast_hash::FastMap;

pub const ACC_PUBLIC: u16 = 0x0001;
pub const ACC_PRIVATE: u16 = 0x0002;
pub const ACC_PROTECTED: u16 = 0x0004;
pub const ACC_STATIC: u16 = 0x0008;
pub const ACC_FINAL: u16 = 0x0010;
pub const ACC_SUPER: u16 = 0x0020;
pub const ACC_BRIDGE: u16 = 0x0040;
pub const ACC_VARARGS: u16 = 0x0080;
pub const ACC_INTERFACE: u16 = 0x0200;
pub const ACC_ABSTRACT: u16 = 0x0400;
pub const ACC_SYNTHETIC: u16 = 0x1000;

#[derive(Clone, Debug)]
pub enum CpEntry {
    Utf8(String),
    Integer(i32),
    Float(f32),
    Long(i64),
    Double(f64),
    Class(u16),
    String(u16),
    Fieldref(u16, u16),
    Methodref(u16, u16),
    InterfaceMethodref(u16, u16),
    NameAndType(u16, u16),
    Placeholder,
}

#[derive(Default)]
pub struct ConstantPool {
    entries: Vec<CpEntry>, // 1-based JVM index = vec_idx + 1
    utf8_map: FastMap<String, u16>,
    class_map: FastMap<u16, u16>,
    string_map: FastMap<u16, u16>,
    int_map: FastMap<i32, u16>,
    float_map: FastMap<u32, u16>,
    long_map: FastMap<i64, u16>,
    double_map: FastMap<u64, u16>,
    nat_map: FastMap<u32, u16>,
    field_map: FastMap<u32, u16>,
    method_map: FastMap<u32, u16>,
    iface_method_map: FastMap<u32, u16>,
}

impl ConstantPool {
    #[inline]
    const fn pack_pair(a: u16, b: u16) -> u32 {
        ((a as u32) << 16) | (b as u32)
    }

    pub fn count(&self) -> u16 {
        (self.entries.len() + 1) as u16
    }

    pub fn add_utf8(&mut self, s: &str) -> u16 {
        if let Some(&idx) = self.utf8_map.get(s) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Utf8(s.to_string()));
        self.utf8_map.insert(s.to_string(), idx);
        idx
    }

    pub fn add_integer(&mut self, val: i32) -> u16 {
        if let Some(&idx) = self.int_map.get(&val) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Integer(val));
        self.int_map.insert(val, idx);
        idx
    }

    pub fn add_float(&mut self, val: f32) -> u16 {
        let bits = val.to_bits();
        if let Some(&idx) = self.float_map.get(&bits) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Float(val));
        self.float_map.insert(bits, idx);
        idx
    }

    pub fn add_long(&mut self, val: i64) -> u16 {
        if let Some(&idx) = self.long_map.get(&val) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Long(val));
        self.entries.push(CpEntry::Placeholder);
        self.long_map.insert(val, idx);
        idx
    }

    pub fn add_double(&mut self, val: f64) -> u16 {
        let bits = val.to_bits();
        if let Some(&idx) = self.double_map.get(&bits) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Double(val));
        self.entries.push(CpEntry::Placeholder);
        self.double_map.insert(bits, idx);
        idx
    }

    pub fn add_class(&mut self, internal_name: &str) -> u16 {
        let utf8 = self.add_utf8(internal_name);
        if let Some(&idx) = self.class_map.get(&utf8) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Class(utf8));
        self.class_map.insert(utf8, idx);
        idx
    }

    pub fn add_string(&mut self, s: &str) -> u16 {
        let utf8 = self.add_utf8(s);
        if let Some(&idx) = self.string_map.get(&utf8) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::String(utf8));
        self.string_map.insert(utf8, idx);
        idx
    }

    pub fn add_name_and_type(&mut self, name: &str, desc: &str) -> u16 {
        let n = self.add_utf8(name);
        let d = self.add_utf8(desc);
        let key = Self::pack_pair(n, d);
        if let Some(&idx) = self.nat_map.get(&key) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::NameAndType(n, d));
        self.nat_map.insert(key, idx);
        idx
    }

    pub fn add_fieldref(&mut self, cls: &str, name: &str, desc: &str) -> u16 {
        let c = self.add_class(cls);
        let nat = self.add_name_and_type(name, desc);
        let key = Self::pack_pair(c, nat);
        if let Some(&idx) = self.field_map.get(&key) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Fieldref(c, nat));
        self.field_map.insert(key, idx);
        idx
    }

    pub fn add_methodref(&mut self, cls: &str, name: &str, desc: &str) -> u16 {
        let c = self.add_class(cls);
        let nat = self.add_name_and_type(name, desc);
        let key = Self::pack_pair(c, nat);
        if let Some(&idx) = self.method_map.get(&key) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::Methodref(c, nat));
        self.method_map.insert(key, idx);
        idx
    }

    pub fn add_interface_methodref(&mut self, cls: &str, name: &str, desc: &str) -> u16 {
        let c = self.add_class(cls);
        let nat = self.add_name_and_type(name, desc);
        let key = Self::pack_pair(c, nat);
        if let Some(&idx) = self.iface_method_map.get(&key) {
            return idx;
        }
        let idx = self.count();
        self.entries.push(CpEntry::InterfaceMethodref(c, nat));
        self.iface_method_map.insert(key, idx);
        idx
    }

    fn write_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.count().to_be_bytes());
        for entry in &self.entries {
            match entry {
                CpEntry::Utf8(s) => {
                    out.push(1);
                    let mut modified_utf8_len = 0usize;
                    let needs_mutf8 = s.bytes().any(|b| b == 0);
                    if !needs_mutf8 {
                        let bytes = s.as_bytes();
                        out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
                        out.extend_from_slice(bytes);
                    } else {
                        for &b in s.as_bytes() {
                            modified_utf8_len += if b == 0 { 2 } else { 1 };
                        }
                        out.extend_from_slice(&(modified_utf8_len as u16).to_be_bytes());
                        for &b in s.as_bytes() {
                            if b == 0 {
                                out.push(0xC0);
                                out.push(0x80);
                            } else {
                                out.push(b);
                            }
                        }
                    }
                }
                CpEntry::Integer(v) => {
                    out.push(3);
                    out.extend_from_slice(&v.to_be_bytes());
                }
                CpEntry::Float(v) => {
                    out.push(4);
                    out.extend_from_slice(&v.to_bits().to_be_bytes());
                }
                CpEntry::Long(v) => {
                    out.push(5);
                    out.extend_from_slice(&v.to_be_bytes());
                }
                CpEntry::Double(v) => {
                    out.push(6);
                    out.extend_from_slice(&v.to_bits().to_be_bytes());
                }
                CpEntry::Class(utf8) => {
                    out.push(7);
                    out.extend_from_slice(&utf8.to_be_bytes());
                }
                CpEntry::String(utf8) => {
                    out.push(8);
                    out.extend_from_slice(&utf8.to_be_bytes());
                }
                CpEntry::Fieldref(c, nat) => {
                    out.push(9);
                    out.extend_from_slice(&c.to_be_bytes());
                    out.extend_from_slice(&nat.to_be_bytes());
                }
                CpEntry::Methodref(c, nat) => {
                    out.push(10);
                    out.extend_from_slice(&c.to_be_bytes());
                    out.extend_from_slice(&nat.to_be_bytes());
                }
                CpEntry::InterfaceMethodref(c, nat) => {
                    out.push(11);
                    out.extend_from_slice(&c.to_be_bytes());
                    out.extend_from_slice(&nat.to_be_bytes());
                }
                CpEntry::NameAndType(n, d) => {
                    out.push(12);
                    out.extend_from_slice(&n.to_be_bytes());
                    out.extend_from_slice(&d.to_be_bytes());
                }
                CpEntry::Placeholder => {}
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExceptionHandler {
    pub start_pc: u16,
    pub end_pc: u16,
    pub handler_pc: u16,
    pub catch_type: u16,
}

#[derive(Clone, Debug)]
pub struct CodeAttr {
    pub max_stack: u16,
    pub max_locals: u16,
    pub code: Vec<u8>,
    pub exception_table: Vec<ExceptionHandler>,
}

#[derive(Clone, Debug)]
pub struct FieldInfo {
    pub access_flags: u16,
    pub name_index: u16,
    pub descriptor_index: u16,
}

#[derive(Clone, Debug)]
pub struct MethodInfo {
    pub access_flags: u16,
    pub name_index: u16,
    pub descriptor_index: u16,
    pub code: Option<CodeAttr>,
}

pub struct ClassFileBuilder {
    pub cp: ConstantPool,
    pub access_flags: u16,
    pub this_class: u16,
    pub super_class: u16,
    pub interfaces: Vec<u16>,
    pub fields: Vec<FieldInfo>,
    pub methods: Vec<MethodInfo>,
    pub source_file: Option<u16>,
    code_attr_utf8: u16,
    major_version: u16,
    source_file_utf8: Option<u16>,
    signature: Option<(u16, u16)>,
    inner_classes_attr: Option<u16>,
    inner_classes: Vec<[u16; 4]>,
}

impl ClassFileBuilder {
    pub fn new(internal_name: &str, super_name: &str, access_flags: u16) -> Self {
        let mut cp = ConstantPool::default();
        let this_class = cp.add_class(internal_name);
        let super_class = cp.add_class(super_name);
        let code_attr_utf8 = cp.add_utf8("Code");
        Self {
            cp,
            access_flags,
            this_class,
            super_class,
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            source_file: None,
            code_attr_utf8,
            major_version: 49,
            source_file_utf8: None,
            signature: None,
            inner_classes_attr: None,
            inner_classes: Vec::new(),
        }
    }

    pub fn set_major_version(&mut self, major_version: u16) {
        self.major_version = major_version;
    }

    pub fn set_source_file(&mut self, name: &str) {
        self.source_file_utf8 = Some(self.cp.add_utf8("SourceFile"));
        self.source_file = Some(self.cp.add_utf8(name));
    }

    pub fn set_signature(&mut self, signature: &str) {
        self.signature = Some((self.cp.add_utf8("Signature"), self.cp.add_utf8(signature)));
    }

    pub fn add_inner_class(&mut self, inner: &str, outer: &str, name: &str, access: u16) {
        self.inner_classes_attr = Some(self.cp.add_utf8("InnerClasses"));
        let inner = self.cp.add_class(inner);
        let outer = self.cp.add_class(outer);
        let name = self.cp.add_utf8(name);
        let entry = [inner, outer, name, access];
        if !self.inner_classes.contains(&entry) {
            self.inner_classes.push(entry);
        }
    }

    pub fn add_interface(&mut self, internal_name: &str) {
        let idx = self.cp.add_class(internal_name);
        self.interfaces.push(idx);
    }

    pub fn add_field(&mut self, access_flags: u16, name: &str, desc: &str) {
        let name_index = self.cp.add_utf8(name);
        let descriptor_index = self.cp.add_utf8(desc);
        self.fields.push(FieldInfo {
            access_flags,
            name_index,
            descriptor_index,
        });
    }

    pub fn add_method(
        &mut self,
        access_flags: u16,
        name: &str,
        desc: &str,
        code: Option<CodeAttr>,
    ) {
        let name_index = self.cp.add_utf8(name);
        let descriptor_index = self.cp.add_utf8(desc);
        self.methods.push(MethodInfo {
            access_flags,
            name_index,
            descriptor_index,
            code,
        });
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2048);
        // Magic + Java 5 classfile format (v49.0): eliminates StackMapTable verification failures.
        out.extend_from_slice(&0xCAFEBABEu32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&self.major_version.to_be_bytes());

        self.cp.write_to(&mut out);

        out.extend_from_slice(&self.access_flags.to_be_bytes());
        out.extend_from_slice(&self.this_class.to_be_bytes());
        out.extend_from_slice(&self.super_class.to_be_bytes());

        out.extend_from_slice(&(self.interfaces.len() as u16).to_be_bytes());
        for &i in &self.interfaces {
            out.extend_from_slice(&i.to_be_bytes());
        }

        out.extend_from_slice(&(self.fields.len() as u16).to_be_bytes());
        for f in &self.fields {
            out.extend_from_slice(&f.access_flags.to_be_bytes());
            out.extend_from_slice(&f.name_index.to_be_bytes());
            out.extend_from_slice(&f.descriptor_index.to_be_bytes());
            out.extend_from_slice(&0u16.to_be_bytes());
        }

        out.extend_from_slice(&(self.methods.len() as u16).to_be_bytes());
        for m in &self.methods {
            out.extend_from_slice(&m.access_flags.to_be_bytes());
            out.extend_from_slice(&m.name_index.to_be_bytes());
            out.extend_from_slice(&m.descriptor_index.to_be_bytes());
            if let Some(ref c) = m.code {
                out.extend_from_slice(&1u16.to_be_bytes());
                out.extend_from_slice(&self.code_attr_utf8.to_be_bytes());
                let attr_len = 2 + 2 + 4 + c.code.len() + 2 + (c.exception_table.len() * 8) + 2;
                out.extend_from_slice(&(attr_len as u32).to_be_bytes());
                out.extend_from_slice(&c.max_stack.to_be_bytes());
                out.extend_from_slice(&c.max_locals.to_be_bytes());
                out.extend_from_slice(&(c.code.len() as u32).to_be_bytes());
                out.extend_from_slice(&c.code);
                out.extend_from_slice(&(c.exception_table.len() as u16).to_be_bytes());
                for ex in &c.exception_table {
                    out.extend_from_slice(&ex.start_pc.to_be_bytes());
                    out.extend_from_slice(&ex.end_pc.to_be_bytes());
                    out.extend_from_slice(&ex.handler_pc.to_be_bytes());
                    out.extend_from_slice(&ex.catch_type.to_be_bytes());
                }
                out.extend_from_slice(&0u16.to_be_bytes());
            } else {
                out.extend_from_slice(&0u16.to_be_bytes());
            }
        }

        let source = self.source_file_utf8.zip(self.source_file);
        let attributes = [source, self.signature];
        let count = attributes.iter().flatten().count() as u16 + u16::from(self.inner_classes_attr.is_some());
        out.extend_from_slice(&count.to_be_bytes());
        for (attribute, value) in attributes.into_iter().flatten() {
            out.extend_from_slice(&attribute.to_be_bytes());
            out.extend_from_slice(&2u32.to_be_bytes());
            out.extend_from_slice(&value.to_be_bytes());
        }

        if let Some(attribute) = self.inner_classes_attr {
            out.extend_from_slice(&attribute.to_be_bytes());
            let length = 2 + 8 * self.inner_classes.len() as u32;
            out.extend_from_slice(&length.to_be_bytes());
            out.extend_from_slice(&(self.inner_classes.len() as u16).to_be_bytes());
            for entry in &self.inner_classes {
                for item in entry {
                    out.extend_from_slice(&item.to_be_bytes());
                }
            }
        }

        out
    }
}
