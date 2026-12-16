use crate::classfile::{CodeAttr, ConstantPool, ExceptionHandler};

pub mod op {
    pub const NOP: u8 = 0x00;
    pub const ACONST_NULL: u8 = 0x01;
    pub const ICONST_M1: u8 = 0x02;
    pub const ICONST_0: u8 = 0x03;
    pub const ICONST_1: u8 = 0x04;
    pub const ICONST_2: u8 = 0x05;
    pub const ICONST_3: u8 = 0x06;
    pub const ICONST_4: u8 = 0x07;
    pub const ICONST_5: u8 = 0x08;
    pub const LCONST_0: u8 = 0x09;
    pub const LCONST_1: u8 = 0x0a;
    pub const FCONST_0: u8 = 0x0b;
    pub const FCONST_1: u8 = 0x0c;
    pub const FCONST_2: u8 = 0x0d;
    pub const DCONST_0: u8 = 0x0e;
    pub const DCONST_1: u8 = 0x0f;
    pub const BIPUSH: u8 = 0x10;
    pub const SIPUSH: u8 = 0x11;
    pub const LDC: u8 = 0x12;
    pub const LDC_W: u8 = 0x13;
    pub const LDC2_W: u8 = 0x14;
    pub const ILOAD: u8 = 0x15;
    pub const LLOAD: u8 = 0x16;
    pub const FLOAD: u8 = 0x17;
    pub const DLOAD: u8 = 0x18;
    pub const ALOAD: u8 = 0x19;
    pub const ILOAD_0: u8 = 0x1a;
    pub const LLOAD_0: u8 = 0x1e;
    pub const FLOAD_0: u8 = 0x22;
    pub const DLOAD_0: u8 = 0x26;
    pub const ALOAD_0: u8 = 0x2a;
    pub const IALOAD: u8 = 0x2e;
    pub const LALOAD: u8 = 0x2f;
    pub const FALOAD: u8 = 0x30;
    pub const DALOAD: u8 = 0x31;
    pub const AALOAD: u8 = 0x32;
    pub const BALOAD: u8 = 0x33;
    pub const CALOAD: u8 = 0x34;
    pub const SALOAD: u8 = 0x35;
    pub const ISTORE: u8 = 0x36;
    pub const LSTORE: u8 = 0x37;
    pub const FSTORE: u8 = 0x38;
    pub const DSTORE: u8 = 0x39;
    pub const ASTORE: u8 = 0x3a;
    pub const ISTORE_0: u8 = 0x3b;
    pub const LSTORE_0: u8 = 0x3f;
    pub const FSTORE_0: u8 = 0x43;
    pub const DSTORE_0: u8 = 0x47;
    pub const ASTORE_0: u8 = 0x4b;
    pub const IASTORE: u8 = 0x4f;
    pub const LASTORE: u8 = 0x50;
    pub const FASTORE: u8 = 0x51;
    pub const DASTORE: u8 = 0x52;
    pub const AASTORE: u8 = 0x53;
    pub const BASTORE: u8 = 0x54;
    pub const CASTORE: u8 = 0x55;
    pub const SASTORE: u8 = 0x56;
    pub const POP: u8 = 0x57;
    pub const POP2: u8 = 0x58;
    pub const DUP: u8 = 0x59;
    pub const DUP_X1: u8 = 0x5a;
    pub const DUP2: u8 = 0x5c;
    pub const SWAP: u8 = 0x5f;
    pub const IADD: u8 = 0x60;
    pub const LADD: u8 = 0x61;
    pub const FADD: u8 = 0x62;
    pub const DADD: u8 = 0x63;
    pub const ISUB: u8 = 0x64;
    pub const LSUB: u8 = 0x65;
    pub const FSUB: u8 = 0x66;
    pub const DSUB: u8 = 0x67;
    pub const IMUL: u8 = 0x68;
    pub const LMUL: u8 = 0x69;
    pub const FMUL: u8 = 0x6a;
    pub const DMUL: u8 = 0x6b;
    pub const IDIV: u8 = 0x6c;
    pub const LDIV: u8 = 0x6d;
    pub const FDIV: u8 = 0x6e;
    pub const DDIV: u8 = 0x6f;
    pub const IREM: u8 = 0x70;
    pub const LREM: u8 = 0x71;
    pub const FREM: u8 = 0x72;
    pub const DREM: u8 = 0x73;
    pub const INEG: u8 = 0x74;
    pub const LNEG: u8 = 0x75;
    pub const FNEG: u8 = 0x76;
    pub const DNEG: u8 = 0x77;
    pub const ISHL: u8 = 0x78;
    pub const LSHL: u8 = 0x79;
    pub const ISHR: u8 = 0x7a;
    pub const LSHR: u8 = 0x7b;
    pub const IUSHR: u8 = 0x7c;
    pub const LUSHR: u8 = 0x7d;
    pub const IAND: u8 = 0x7e;
    pub const LAND: u8 = 0x7f;
    pub const IOR: u8 = 0x80;
    pub const LOR: u8 = 0x81;
    pub const IXOR: u8 = 0x82;
    pub const LXOR: u8 = 0x83;
    pub const IINC: u8 = 0x84;
    pub const I2L: u8 = 0x85;
    pub const I2F: u8 = 0x86;
    pub const I2D: u8 = 0x87;
    pub const L2I: u8 = 0x88;
    pub const L2F: u8 = 0x89;
    pub const L2D: u8 = 0x8a;
    pub const F2I: u8 = 0x8b;
    pub const F2L: u8 = 0x8c;
    pub const F2D: u8 = 0x8d;
    pub const D2I: u8 = 0x8e;
    pub const D2L: u8 = 0x8f;
    pub const D2F: u8 = 0x90;
    pub const I2B: u8 = 0x91;
    pub const I2C: u8 = 0x92;
    pub const I2S: u8 = 0x93;
    pub const LCMP: u8 = 0x94;
    pub const FCMPL: u8 = 0x95;
    pub const FCMPG: u8 = 0x96;
    pub const DCMPL: u8 = 0x97;
    pub const DCMPG: u8 = 0x98;
    pub const IFEQ: u8 = 0x99;
    pub const IFNE: u8 = 0x9a;
    pub const IFLT: u8 = 0x9b;
    pub const IFGE: u8 = 0x9c;
    pub const IFGT: u8 = 0x9d;
    pub const IFLE: u8 = 0x9e;
    pub const IF_ICMPEQ: u8 = 0x9f;
    pub const IF_ICMPNE: u8 = 0xa0;
    pub const IF_ICMPLT: u8 = 0xa1;
    pub const IF_ICMPGE: u8 = 0xa2;
    pub const IF_ICMPGT: u8 = 0xa3;
    pub const IF_ICMPLE: u8 = 0xa4;
    pub const IF_ACMPEQ: u8 = 0xa5;
    pub const IF_ACMPNE: u8 = 0xa6;
    pub const GOTO: u8 = 0xa7;
    pub const GOTO_W: u8 = 0xc8;
    pub const IRETURN: u8 = 0xac;
    pub const LRETURN: u8 = 0xad;
    pub const FRETURN: u8 = 0xae;
    pub const DRETURN: u8 = 0xaf;
    pub const ARETURN: u8 = 0xb0;
    pub const RETURN: u8 = 0xb1;
    pub const GETSTATIC: u8 = 0xb2;
    pub const PUTSTATIC: u8 = 0xb3;
    pub const GETFIELD: u8 = 0xb4;
    pub const PUTFIELD: u8 = 0xb5;
    pub const INVOKEVIRTUAL: u8 = 0xb6;
    pub const INVOKESPECIAL: u8 = 0xb7;
    pub const INVOKESTATIC: u8 = 0xb8;
    pub const INVOKEINTERFACE: u8 = 0xb9;
    pub const NEW: u8 = 0xbb;
    pub const NEWARRAY: u8 = 0xbc;
    pub const ANEWARRAY: u8 = 0xbd;
    pub const ARRAYLENGTH: u8 = 0xbe;
    pub const ATHROW: u8 = 0xbf;
    pub const CHECKCAST: u8 = 0xc0;
    pub const INSTANCEOF: u8 = 0xc1;
    pub const WIDE: u8 = 0xc4;
    pub const IFNULL: u8 = 0xc6;
    pub const IFNONNULL: u8 = 0xc7;
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum JvmType {
    Void,
    Boolean,
    Byte,
    Short,
    Char,
    Int,
    Long,
    Float,
    Double,
    Ref,
}

impl JvmType {
    pub const fn slots(self) -> u16 {
        match self {
            Self::Long | Self::Double => 2,
            Self::Void => 0,
            _ => 1,
        }
    }
}

pub struct CodeBuilder {
    pub code: Vec<u8>,
    pub exception_table: Vec<ExceptionHandler>,
    pub max_branch_target: usize,
    pub last_was_terminator: bool,
}

impl Default for CodeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl CodeBuilder {
    pub fn new() -> Self {
        Self {
            code: Vec::with_capacity(256),
            exception_table: Vec::new(),
            max_branch_target: 0,
            last_was_terminator: false,
        }
    }

    #[inline(always)]
    pub fn pc(&self) -> usize {
        self.code.len()
    }

    #[inline(always)]
    pub fn emit_u8(&mut self, b: u8) {
        self.code.push(b);
        self.last_was_terminator = matches!(
            b,
            op::RETURN
                | op::IRETURN
                | op::LRETURN
                | op::FRETURN
                | op::DRETURN
                | op::ARETURN
                | op::ATHROW
        );
    }

    #[inline(always)]
    pub fn emit_u16(&mut self, v: u16) {
        self.code.extend_from_slice(&v.to_be_bytes());
        self.last_was_terminator = false;
    }

    #[inline(always)]
    pub fn emit_i16(&mut self, v: i16) {
        self.code.extend_from_slice(&v.to_be_bytes());
        self.last_was_terminator = false;
    }

    #[inline]
    pub fn emit_op_u16(&mut self, opcode: u8, operand: u16) {
        self.code.push(opcode);
        self.code.extend_from_slice(&operand.to_be_bytes());
        self.last_was_terminator = false;
    }

    pub fn emit_ldc(&mut self, index: u16) {
        if index <= 255 {
            self.emit_u8(op::LDC);
            self.code.push(index as u8);
            self.last_was_terminator = false;
        } else {
            self.emit_op_u16(op::LDC_W, index);
        }
    }

    pub fn emit_push_int(&mut self, cp: &mut ConstantPool, val: i64) {
        match val {
            -1 => self.emit_u8(op::ICONST_M1),
            0 => self.emit_u8(op::ICONST_0),
            1 => self.emit_u8(op::ICONST_1),
            2 => self.emit_u8(op::ICONST_2),
            3 => self.emit_u8(op::ICONST_3),
            4 => self.emit_u8(op::ICONST_4),
            5 => self.emit_u8(op::ICONST_5),
            -128..=127 => {
                self.code.push(op::BIPUSH);
                self.code.push(val as i8 as u8);
                self.last_was_terminator = false;
            }
            -32768..=32767 => {
                self.code.push(op::SIPUSH);
                self.emit_i16(val as i16);
            }
            _ => {
                let idx = cp.add_integer(val as i32);
                self.emit_ldc(idx);
            }
        }
    }

    pub fn emit_push_long(&mut self, cp: &mut ConstantPool, val: i64) {
        match val {
            0 => self.emit_u8(op::LCONST_0),
            1 => self.emit_u8(op::LCONST_1),
            _ => {
                let idx = cp.add_long(val);
                self.emit_op_u16(op::LDC2_W, idx);
            }
        }
    }

    pub fn emit_push_float(&mut self, cp: &mut ConstantPool, val: f32) {
        if val == 0.0 && val.is_sign_positive() {
            self.emit_u8(op::FCONST_0);
        } else if val == 1.0 {
            self.emit_u8(op::FCONST_1);
        } else if val == 2.0 {
            self.emit_u8(op::FCONST_2);
        } else {
            let idx = cp.add_float(val);
            self.emit_ldc(idx);
        }
    }

    pub fn emit_push_double(&mut self, cp: &mut ConstantPool, val: f64) {
        if val == 0.0 && val.is_sign_positive() {
            self.emit_u8(op::DCONST_0);
        } else if val == 1.0 {
            self.emit_u8(op::DCONST_1);
        } else {
            let idx = cp.add_double(val);
            self.emit_op_u16(op::LDC2_W, idx);
        }
    }

    pub fn emit_push_string(&mut self, cp: &mut ConstantPool, s: &str) {
        let idx = cp.add_string(s);
        self.emit_ldc(idx);
    }

    pub fn emit_load(&mut self, ty: JvmType, slot: u16) {
        let (short_base, wide_op) = match ty {
            JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                (op::ILOAD_0, op::ILOAD)
            }
            JvmType::Long => (op::LLOAD_0, op::LLOAD),
            JvmType::Float => (op::FLOAD_0, op::FLOAD),
            JvmType::Double => (op::DLOAD_0, op::DLOAD),
            JvmType::Ref => (op::ALOAD_0, op::ALOAD),
            JvmType::Void => return,
        };
        if slot < 4 {
            self.emit_u8(short_base + slot as u8);
        } else if slot <= 255 {
            self.code.push(wide_op);
            self.code.push(slot as u8);
            self.last_was_terminator = false;
        } else {
            self.code.push(op::WIDE);
            self.code.push(wide_op);
            self.emit_u16(slot);
        }
    }

    pub fn emit_store(&mut self, ty: JvmType, slot: u16) {
        let (short_base, wide_op) = match ty {
            JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                (op::ISTORE_0, op::ISTORE)
            }
            JvmType::Long => (op::LSTORE_0, op::LSTORE),
            JvmType::Float => (op::FSTORE_0, op::FSTORE),
            JvmType::Double => (op::DSTORE_0, op::DSTORE),
            JvmType::Ref => (op::ASTORE_0, op::ASTORE),
            JvmType::Void => return,
        };
        if slot < 4 {
            self.emit_u8(short_base + slot as u8);
        } else if slot <= 255 {
            self.code.push(wide_op);
            self.code.push(slot as u8);
            self.last_was_terminator = false;
        } else {
            self.code.push(op::WIDE);
            self.code.push(wide_op);
            self.emit_u16(slot);
        }
    }

    pub fn emit_return(&mut self, ty: JvmType) {
        match ty {
            JvmType::Void => self.emit_u8(op::RETURN),
            JvmType::Int | JvmType::Boolean | JvmType::Byte | JvmType::Short | JvmType::Char => {
                self.emit_u8(op::IRETURN)
            }
            JvmType::Long => self.emit_u8(op::LRETURN),
            JvmType::Double => self.emit_u8(op::DRETURN),
            JvmType::Float => self.emit_u8(op::FRETURN),
            JvmType::Ref => self.emit_u8(op::ARETURN),
        }
    }

    pub fn emit_branch(&mut self, opcode: u8) -> usize {
        let branch_pc = self.pc();
        self.code.push(opcode);
        self.emit_i16(0);
        branch_pc
    }

    pub fn patch_branch(&mut self, branch_pc: usize) {
        let target_usize = self.pc();
        if target_usize > self.max_branch_target {
            self.max_branch_target = target_usize;
        }
        let target = target_usize as i32;
        let offset = (target - branch_pc as i32) as i16;
        let bytes = offset.to_be_bytes();
        self.code[branch_pc + 1] = bytes[0];
        self.code[branch_pc + 2] = bytes[1];
    }

    pub fn emit_branch_to(&mut self, opcode: u8, target_pc: usize) {
        if target_pc > self.max_branch_target {
            self.max_branch_target = target_pc;
        }
        let branch_pc = self.pc();
        let offset = (target_pc as i32 - branch_pc as i32) as i16;
        self.code.push(opcode);
        self.emit_i16(offset);
    }

    pub fn emit_goto_w(&mut self, target_pc: usize) {
        self.max_branch_target = self.max_branch_target.max(target_pc);
        let offset = target_pc as i32 - self.pc() as i32;
        self.code.push(op::GOTO_W);
        self.code.extend_from_slice(&offset.to_be_bytes());
        self.last_was_terminator = true;
    }

    pub fn emit_invoke_interface(&mut self, cp_idx: u16, arg_slots_plus_this: u8) {
        self.code.push(op::INVOKEINTERFACE);
        self.emit_u16(cp_idx);
        self.code.push(arg_slots_plus_this);
        self.code.push(0);
        self.last_was_terminator = false;
    }

    pub fn emit_iinc_u16(&mut self, slot: u16, delta: i8) {
        if slot <= 255 {
            self.code.push(op::IINC);
            self.code.push(slot as u8);
            self.code.push(delta as u8);
            self.last_was_terminator = false;
        } else {
            self.code.push(op::WIDE);
            self.code.push(op::IINC);
            self.emit_u16(slot);
            self.emit_i16(delta as i16);
        }
    }

    pub fn emit_iinc(&mut self, slot: u8, delta: i8) {
        self.code.push(op::IINC);
        self.code.push(slot);
        self.code.push(delta as u8);
        self.last_was_terminator = false;
    }

    pub fn finish(self, max_stack: u16, max_locals: u16) -> CodeAttr {
        CodeAttr {
            max_stack,
            max_locals,
            code: self.code,
            exception_table: self.exception_table,
        }
    }
}
