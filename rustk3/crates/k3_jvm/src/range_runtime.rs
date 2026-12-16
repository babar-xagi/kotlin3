use super::{JvmCompiler, MethodGen};
use crate::bytecode::{CodeBuilder, JvmType, op};
use crate::classfile::{
    ACC_FINAL, ACC_PRIVATE, ACC_PUBLIC, ACC_STATIC, ACC_SUPER, ClassFileBuilder,
};
use crate::jar::JarEntry;

impl JvmCompiler<'_> {
    pub(super) fn emit_closed_range_class(&mut self, name: &str, endpoint: JvmType) {
        let class = format!("{}{name}", self.pkg_prefix);
        let value = MethodGen::elem_type_info(endpoint);
        let mut cf = ClassFileBuilder::new(&class, "java/lang/Object", ACC_PUBLIC | ACC_SUPER);
        let (first, last) = (
            cf.cp.add_fieldref(&class, "start", &value.desc),
            cf.cp.add_fieldref(&class, "endInclusive", &value.desc),
        );
        cf.add_field(ACC_PUBLIC | ACC_FINAL, "start", &value.desc);
        cf.add_field(ACC_PUBLIC | ACC_FINAL, "endInclusive", &value.desc);
        cf.add_field(ACC_PRIVATE | ACC_FINAL, "inclusive", "Z");
        let inclusive = cf.cp.add_fieldref(&class, "inclusive", "Z");
        let mut init = CodeBuilder::new();
        let object_init = cf.cp.add_methodref("java/lang/Object", "<init>", "()V");
        init.emit_load(JvmType::Ref, 0);
        init.emit_op_u16(op::INVOKESPECIAL, object_init);
        for (field, index) in [(first, 1), (last, 1 + endpoint.slots())] {
            init.emit_load(JvmType::Ref, 0);
            init.emit_load(endpoint, index);
            init.emit_op_u16(op::PUTFIELD, field);
        }
        init.emit_load(JvmType::Ref, 0);
        init.emit_load(JvmType::Boolean, 1 + 2 * endpoint.slots());
        init.emit_op_u16(op::PUTFIELD, inclusive);
        init.emit_u8(op::RETURN);
        cf.add_method(
            ACC_PUBLIC,
            "<init>",
            &format!("({0}{0}Z)V", value.desc),
            Some(init.finish(4, 2 + 2 * endpoint.slots())),
        );

        let mut contains = CodeBuilder::new();
        let mut absent = Vec::new();
        for (field, failure) in [(first, op::IFLT), (last, op::IFGT)] {
            contains.emit_load(endpoint, 1);
            if endpoint == JvmType::Ref {
                let comparable = cf.cp.add_class("java/lang/Comparable");
                contains.emit_op_u16(op::CHECKCAST, comparable);
            }
            contains.emit_load(JvmType::Ref, 0);
            contains.emit_op_u16(op::GETFIELD, field);
            if endpoint == JvmType::Ref {
                let compare = cf.cp.add_interface_methodref(
                    "java/lang/Comparable",
                    "compareTo",
                    "(Ljava/lang/Object;)I",
                );
                contains.emit_invoke_interface(compare, 2);
            } else {
                // NaN fails both the lower and the upper bound comparison.
                contains.emit_u8(if failure == op::IFLT {
                    op::DCMPL
                } else {
                    op::DCMPG
                });
            }
            if failure == op::IFLT {
                absent.push(contains.emit_branch(failure));
            } else {
                let cmp_slot = 1 + endpoint.slots();
                contains.emit_store(JvmType::Int, cmp_slot);
                contains.emit_load(JvmType::Int, cmp_slot);
                absent.push(contains.emit_branch(op::IFGT));
                contains.emit_load(JvmType::Int, cmp_slot);
                let below = contains.emit_branch(op::IFLT);
                contains.emit_load(JvmType::Ref, 0);
                contains.emit_op_u16(op::GETFIELD, inclusive);
                contains.emit_u8(op::IRETURN);
                contains.patch_branch(below);
                contains.emit_u8(op::ICONST_1);
                contains.emit_u8(op::IRETURN);
            }
        }
        for branch in absent {
            contains.patch_branch(branch);
        }
        contains.emit_u8(op::ICONST_0);
        contains.emit_u8(op::IRETURN);
        cf.add_method(
            ACC_PUBLIC,
            "contains",
            &format!("({})Z", value.desc),
            Some(contains.finish(4, 2 + endpoint.slots())),
        );
        self.entries.push(JarEntry {
            name: format!("{class}.class"),
            data: cf.to_bytes(),
        });
    }

    pub(super) fn emit_progression_class(&mut self, element: JvmType) {
        let range = self.progression_type(element);
        let class = range.internal_class.as_deref().unwrap();
        if self.emitted_classes.insert(class.to_string(), ()).is_some() {
            return;
        }
        let value = MethodGen::elem_type_info(element);
        let step = MethodGen::elem_type_info(if element == JvmType::Long {
            JvmType::Long
        } else {
            JvmType::Int
        });
        let mut cf = ClassFileBuilder::new(class, "java/lang/Object", ACC_PUBLIC | ACC_SUPER);
        let fields = [
            ("first", &value.desc),
            ("last", &value.desc),
            ("step", &step.desc),
        ];
        for (name, desc) in fields {
            cf.add_field(ACC_PUBLIC | ACC_FINAL, name, desc);
        }
        let [first_field, last_field, step_field] =
            fields.map(|(name, desc)| cf.cp.add_fieldref(class, name, desc));

        let mut check = CodeBuilder::new();
        check.emit_load(JvmType::Long, 0);
        check.emit_u8(op::LCONST_0);
        check.emit_u8(op::LCMP);
        let positive = check.emit_branch(op::IFGT);
        let error = cf.cp.add_class("java/lang/IllegalArgumentException");
        let error_init = cf.cp.add_methodref(
            "java/lang/IllegalArgumentException",
            "<init>",
            "(Ljava/lang/String;)V",
        );
        let builder = cf.cp.add_class("java/lang/StringBuilder");
        let builder_init =
            cf.cp
                .add_methodref("java/lang/StringBuilder", "<init>", "(Ljava/lang/String;)V");
        let append_long = cf.cp.add_methodref(
            "java/lang/StringBuilder",
            "append",
            "(J)Ljava/lang/StringBuilder;",
        );
        let append_string = cf.cp.add_methodref(
            "java/lang/StringBuilder",
            "append",
            "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
        );
        let to_string = cf.cp.add_methodref(
            "java/lang/StringBuilder",
            "toString",
            "()Ljava/lang/String;",
        );
        let message = cf.cp.add_string("Step must be positive, was: ");
        let period = cf.cp.add_string(".");
        check.emit_op_u16(op::NEW, error);
        check.emit_u8(op::DUP);
        check.emit_op_u16(op::NEW, builder);
        check.emit_u8(op::DUP);
        check.emit_ldc(message);
        check.emit_op_u16(op::INVOKESPECIAL, builder_init);
        check.emit_load(JvmType::Long, 0);
        check.emit_op_u16(op::INVOKEVIRTUAL, append_long);
        check.emit_ldc(period);
        check.emit_op_u16(op::INVOKEVIRTUAL, append_string);
        check.emit_op_u16(op::INVOKEVIRTUAL, to_string);
        check.emit_op_u16(op::INVOKESPECIAL, error_init);
        check.emit_u8(op::ATHROW);
        check.patch_branch(positive);
        check.emit_load(JvmType::Long, 0);
        check.emit_u8(op::LRETURN);
        cf.add_method(
            ACC_STATIC | ACC_PUBLIC,
            "checkStep",
            "(J)J",
            Some(check.finish(6, 2)),
        );

        // Compute the reachable endpoint using residues, since subtracting two
        // progression endpoints directly can overflow even in Long arithmetic.
        let floor_mod = cf.cp.add_methodref("java/lang/Math", "floorMod", "(JJ)J");
        let mut end = CodeBuilder::new();
        end.emit_load(JvmType::Long, 4);
        end.emit_u8(op::LCONST_0);
        end.emit_u8(op::LCMP);
        let descending = end.emit_branch(op::IFLT);
        let mut empty = Vec::new();
        for (first, last, comparison, arithmetic) in
            [(0, 2, op::IFGE, op::LSUB), (2, 0, op::IFLE, op::LADD)]
        {
            if first == 2 {
                end.patch_branch(descending);
            }
            end.emit_load(JvmType::Long, 0);
            end.emit_load(JvmType::Long, 2);
            end.emit_u8(op::LCMP);
            empty.push(end.emit_branch(comparison));
            end.emit_load(JvmType::Long, 4);
            if first == 2 {
                end.emit_u8(op::LNEG);
            }
            end.emit_store(JvmType::Long, 6);
            end.emit_load(JvmType::Long, 2);
            end.emit_load(JvmType::Long, last);
            end.emit_load(JvmType::Long, 6);
            end.emit_op_u16(op::INVOKESTATIC, floor_mod);
            end.emit_load(JvmType::Long, first);
            end.emit_load(JvmType::Long, 6);
            end.emit_op_u16(op::INVOKESTATIC, floor_mod);
            end.emit_u8(op::LSUB);
            end.emit_load(JvmType::Long, 6);
            end.emit_op_u16(op::INVOKESTATIC, floor_mod);
            end.emit_u8(arithmetic);
            end.emit_u8(op::LRETURN);
        }
        for branch in empty {
            end.patch_branch(branch);
        }
        end.emit_load(JvmType::Long, 2);
        end.emit_u8(op::LRETURN);
        cf.add_method(
            ACC_STATIC | ACC_PUBLIC,
            "reachableLast",
            "(JJJ)J",
            Some(end.finish(8, 8)),
        );

        let class_index = cf.cp.add_class(class);
        let object_init = cf.cp.add_methodref("java/lang/Object", "<init>", "()V");
        let reachable_last = cf.cp.add_methodref(class, "reachableLast", "(JJJ)J");
        let check_step = cf.cp.add_methodref(class, "checkStep", "(J)J");
        let init_desc = format!("({0}{0}{1})V", value.desc, step.desc);
        let init_method = cf.cp.add_methodref(class, "<init>", &init_desc);
        let wide = element == JvmType::Long;
        let load_wide = |code: &mut CodeBuilder, ty, slot| {
            code.emit_load(ty, slot);
            if ty != JvmType::Long {
                code.emit_u8(op::I2L);
            }
        };
        let get_wide = |code: &mut CodeBuilder, field| {
            code.emit_load(JvmType::Ref, 0);
            code.emit_op_u16(op::GETFIELD, field);
            if !wide {
                code.emit_u8(op::I2L);
            }
        };
        let step_slot = 1 + 2 * element.slots();
        let mut init = CodeBuilder::new();
        init.emit_load(JvmType::Ref, 0);
        init.emit_op_u16(op::INVOKESPECIAL, object_init);
        init.emit_load(JvmType::Ref, 0);
        init.emit_load(element, 1);
        init.emit_op_u16(op::PUTFIELD, first_field);
        init.emit_load(JvmType::Ref, 0);
        load_wide(&mut init, element, 1);
        load_wide(&mut init, element, 1 + element.slots());
        load_wide(&mut init, step.jvm, step_slot);
        init.emit_op_u16(op::INVOKESTATIC, reachable_last);
        if !wide {
            init.emit_u8(op::L2I);
        }
        init.emit_op_u16(op::PUTFIELD, last_field);
        init.emit_load(JvmType::Ref, 0);
        init.emit_load(step.jvm, step_slot);
        init.emit_op_u16(op::PUTFIELD, step_field);
        init.emit_u8(op::RETURN);
        cf.add_method(
            ACC_PUBLIC,
            "<init>",
            &init_desc,
            Some(init.finish(8, step_slot + step.jvm.slots())),
        );

        let mut contains = CodeBuilder::new();
        get_wide(&mut contains, step_field);
        contains.emit_u8(op::LCONST_0);
        contains.emit_u8(op::LCMP);
        let descending = contains.emit_branch(op::IFLT);
        let mut absent = Vec::new();
        let mut ascending_done = None;
        for (lower, upper) in [(first_field, last_field), (last_field, first_field)] {
            if lower == last_field {
                contains.patch_branch(descending);
            }
            for (field, branch) in [(lower, op::IFLT), (upper, op::IFGT)] {
                contains.emit_load(JvmType::Long, 1);
                get_wide(&mut contains, field);
                contains.emit_u8(op::LCMP);
                absent.push(contains.emit_branch(branch));
            }
            if lower == first_field {
                ascending_done = Some(contains.emit_branch(op::GOTO));
            }
        }
        // The positive and negative directions reach the same residue test.
        contains.patch_branch(ascending_done.unwrap());
        contains.emit_load(JvmType::Long, 1);
        get_wide(&mut contains, step_field);
        contains.emit_op_u16(op::INVOKESTATIC, floor_mod);
        get_wide(&mut contains, first_field);
        get_wide(&mut contains, step_field);
        contains.emit_op_u16(op::INVOKESTATIC, floor_mod);
        contains.emit_u8(op::LCMP);
        absent.push(contains.emit_branch(op::IFNE));
        contains.emit_u8(op::ICONST_1);
        contains.emit_u8(op::IRETURN);
        for branch in absent {
            contains.patch_branch(branch);
        }
        contains.emit_u8(op::ICONST_0);
        contains.emit_u8(op::IRETURN);
        cf.add_method(ACC_PUBLIC, "contains", "(J)Z", Some(contains.finish(6, 3)));
        if !wide {
            let mut narrow = CodeBuilder::new();
            let contains_long = cf.cp.add_methodref(class, "contains", "(J)Z");
            narrow.emit_load(JvmType::Ref, 0);
            load_wide(&mut narrow, element, 1);
            narrow.emit_op_u16(op::INVOKEVIRTUAL, contains_long);
            narrow.emit_u8(op::IRETURN);
            cf.add_method(
                ACC_PUBLIC,
                "contains",
                &format!("({})Z", value.desc),
                Some(narrow.finish(3, 2)),
            );
        }

        let mut empty = CodeBuilder::new();
        get_wide(&mut empty, step_field);
        empty.emit_u8(op::LCONST_0);
        empty.emit_u8(op::LCMP);
        let descending = empty.emit_branch(op::IFLT);
        get_wide(&mut empty, first_field);
        get_wide(&mut empty, last_field);
        empty.emit_u8(op::LCMP);
        let ascending_empty = empty.emit_branch(op::IFGT);
        let nonempty = empty.emit_branch(op::GOTO);
        empty.patch_branch(descending);
        get_wide(&mut empty, last_field);
        get_wide(&mut empty, first_field);
        empty.emit_u8(op::LCMP);
        let descending_empty = empty.emit_branch(op::IFGT);
        empty.patch_branch(nonempty);
        empty.emit_u8(op::ICONST_0);
        empty.emit_u8(op::IRETURN);
        empty.patch_branch(ascending_empty);
        empty.patch_branch(descending_empty);
        empty.emit_u8(op::ICONST_1);
        empty.emit_u8(op::IRETURN);
        cf.add_method(ACC_PUBLIC, "isEmpty", "()Z", Some(empty.finish(4, 1)));

        let mut until = CodeBuilder::new();
        until.emit_op_u16(op::NEW, class_index);
        until.emit_u8(op::DUP);
        load_wide(&mut until, element, element.slots());
        let minimum = match element {
            JvmType::Long => i64::MIN,
            JvmType::Char => 0,
            _ => i64::from(i32::MIN),
        };
        until.emit_push_long(&mut cf.cp, minimum);
        until.emit_u8(op::LCMP);
        let empty = until.emit_branch(op::IFEQ);
        until.emit_load(element, 0);
        until.emit_load(element, element.slots());
        if wide {
            until.emit_u8(op::LCONST_1);
            until.emit_u8(op::LSUB);
        } else {
            until.emit_u8(op::ICONST_1);
            until.emit_u8(op::ISUB);
        }
        let ready = until.emit_branch(op::GOTO);
        until.patch_branch(empty);
        until.emit_u8(if wide { op::LCONST_1 } else { op::ICONST_1 });
        until.emit_u8(if wide { op::LCONST_0 } else { op::ICONST_0 });
        until.patch_branch(ready);
        until.emit_u8(if wide { op::LCONST_1 } else { op::ICONST_1 });
        until.emit_op_u16(op::INVOKESPECIAL, init_method);
        until.emit_u8(op::ARETURN);
        let bound_desc = format!("({0}{0}){1}", value.desc, range.desc);
        cf.add_method(
            ACC_PUBLIC | ACC_STATIC,
            "until",
            &bound_desc,
            Some(until.finish(8, 2 * element.slots())),
        );

        let mut reverse = CodeBuilder::new();
        reverse.emit_op_u16(op::NEW, class_index);
        reverse.emit_u8(op::DUP);
        for field in [last_field, first_field, step_field] {
            reverse.emit_load(JvmType::Ref, 0);
            reverse.emit_op_u16(op::GETFIELD, field);
        }
        reverse.emit_u8(if wide { op::LNEG } else { op::INEG });
        reverse.emit_op_u16(op::INVOKESPECIAL, init_method);
        reverse.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "reversed",
            &format!("(){}", range.desc),
            Some(reverse.finish(8, 1)),
        );

        let mut stepped = CodeBuilder::new();
        load_wide(&mut stepped, step.jvm, 1);
        stepped.emit_op_u16(op::INVOKESTATIC, check_step);
        if !wide {
            stepped.emit_u8(op::L2I);
        }
        stepped.emit_store(step.jvm, 1);
        stepped.emit_op_u16(op::NEW, class_index);
        stepped.emit_u8(op::DUP);
        for field in [first_field, last_field] {
            stepped.emit_load(JvmType::Ref, 0);
            stepped.emit_op_u16(op::GETFIELD, field);
        }
        get_wide(&mut stepped, step_field);
        stepped.emit_u8(op::LCONST_0);
        stepped.emit_u8(op::LCMP);
        let descending = stepped.emit_branch(op::IFLT);
        stepped.emit_load(step.jvm, 1);
        let ready = stepped.emit_branch(op::GOTO);
        stepped.patch_branch(descending);
        stepped.emit_load(step.jvm, 1);
        stepped.emit_u8(if wide { op::LNEG } else { op::INEG });
        stepped.patch_branch(ready);
        stepped.emit_op_u16(op::INVOKESPECIAL, init_method);
        stepped.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "step",
            &format!("({}){}", step.desc, range.desc),
            Some(stepped.finish(10, 1 + step.jvm.slots())),
        );

        let iterator_class = format!("{class}Iterator");
        let iterator_index = cf.cp.add_class(&iterator_class);
        let iterator_init = cf.cp.add_methodref(&iterator_class, "<init>", "(JJJZ)V");
        let is_empty = cf.cp.add_methodref(class, "isEmpty", "()Z");
        let mut iterator = CodeBuilder::new();
        iterator.emit_op_u16(op::NEW, iterator_index);
        iterator.emit_u8(op::DUP);
        for field in [first_field, last_field, step_field] {
            get_wide(&mut iterator, field);
        }
        iterator.emit_load(JvmType::Ref, 0);
        iterator.emit_op_u16(op::INVOKEVIRTUAL, is_empty);
        iterator.emit_u8(op::ICONST_1);
        iterator.emit_u8(op::IXOR);
        iterator.emit_op_u16(op::INVOKESPECIAL, iterator_init);
        iterator.emit_u8(op::ARETURN);
        cf.add_interface("java/lang/Iterable");
        cf.add_method(
            ACC_PUBLIC,
            "iterator",
            "()Ljava/util/Iterator;",
            Some(iterator.finish(10, 1)),
        );

        let list_class = cf.cp.add_class("java/util/ArrayList");
        let list_init = cf.cp.add_methodref("java/util/ArrayList", "<init>", "()V");
        let add = cf
            .cp
            .add_methodref("java/util/ArrayList", "add", "(Ljava/lang/Object;)Z");
        let get_iterator = cf
            .cp
            .add_methodref(class, "iterator", "()Ljava/util/Iterator;");
        let has_next = cf
            .cp
            .add_interface_methodref("java/util/Iterator", "hasNext", "()Z");
        let next =
            cf.cp
                .add_interface_methodref("java/util/Iterator", "next", "()Ljava/lang/Object;");
        let mut list = CodeBuilder::new();
        list.emit_op_u16(op::NEW, list_class);
        list.emit_u8(op::DUP);
        list.emit_op_u16(op::INVOKESPECIAL, list_init);
        list.emit_store(JvmType::Ref, 1);
        list.emit_load(JvmType::Ref, 0);
        list.emit_op_u16(op::INVOKEVIRTUAL, get_iterator);
        list.emit_store(JvmType::Ref, 2);
        let top = list.pc();
        list.emit_load(JvmType::Ref, 2);
        list.emit_invoke_interface(has_next, 1);
        let done = list.emit_branch(op::IFEQ);
        list.emit_load(JvmType::Ref, 1);
        list.emit_load(JvmType::Ref, 2);
        list.emit_invoke_interface(next, 1);
        list.emit_op_u16(op::INVOKEVIRTUAL, add);
        list.emit_u8(op::POP);
        list.emit_branch_to(op::GOTO, top);
        list.patch_branch(done);
        list.emit_load(JvmType::Ref, 1);
        list.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "toList",
            "()Ljava/util/List;",
            Some(list.finish(2, 3)),
        );

        self.entries.push(JarEntry {
            name: format!("{class}.class"),
            data: cf.to_bytes(),
        });
        self.emit_progression_iterator(&iterator_class, element);
    }

    fn emit_progression_iterator(&mut self, class: &str, element: JvmType) {
        let mut cf = ClassFileBuilder::new(class, "java/lang/Object", ACC_FINAL | ACC_SUPER);
        cf.add_interface("java/util/Iterator");
        let fields = [
            ("cursor", "J", JvmType::Long, 1),
            ("last", "J", JvmType::Long, 3),
            ("step", "J", JvmType::Long, 5),
            ("hasNext", "Z", JvmType::Boolean, 7),
        ];
        let refs = fields.map(|(name, desc, _, _)| cf.cp.add_fieldref(class, name, desc));
        let [cursor, last, step, has_next] = refs;
        let mut init = CodeBuilder::new();
        init.emit_load(JvmType::Ref, 0);
        let object_init = cf.cp.add_methodref("java/lang/Object", "<init>", "()V");
        init.emit_op_u16(op::INVOKESPECIAL, object_init);
        for ((name, desc, kind, index), field) in fields.into_iter().zip(refs) {
            cf.add_field(ACC_PRIVATE, name, desc);
            init.emit_load(JvmType::Ref, 0);
            init.emit_load(kind, index);
            init.emit_op_u16(op::PUTFIELD, field);
        }
        init.emit_u8(op::RETURN);
        cf.add_method(ACC_PUBLIC, "<init>", "(JJJZ)V", Some(init.finish(3, 8)));

        let mut has = CodeBuilder::new();
        has.emit_load(JvmType::Ref, 0);
        has.emit_op_u16(op::GETFIELD, has_next);
        has.emit_u8(op::IRETURN);
        cf.add_method(ACC_PUBLIC, "hasNext", "()Z", Some(has.finish(1, 1)));

        let mut next = CodeBuilder::new();
        next.emit_load(JvmType::Ref, 0);
        next.emit_op_u16(op::GETFIELD, has_next);
        let available = next.emit_branch(op::IFNE);
        let error = cf.cp.add_class("java/util/NoSuchElementException");
        let error_init = cf
            .cp
            .add_methodref("java/util/NoSuchElementException", "<init>", "()V");
        next.emit_op_u16(op::NEW, error);
        next.emit_u8(op::DUP);
        next.emit_op_u16(op::INVOKESPECIAL, error_init);
        next.emit_u8(op::ATHROW);
        next.patch_branch(available);
        next.emit_load(JvmType::Ref, 0);
        next.emit_op_u16(op::GETFIELD, cursor);
        next.emit_store(JvmType::Long, 1);
        next.emit_load(JvmType::Long, 1);
        next.emit_load(JvmType::Ref, 0);
        next.emit_op_u16(op::GETFIELD, last);
        next.emit_u8(op::LCMP);
        let more = next.emit_branch(op::IFNE);
        next.emit_load(JvmType::Ref, 0);
        next.emit_u8(op::ICONST_0);
        next.emit_op_u16(op::PUTFIELD, has_next);
        let result = next.emit_branch(op::GOTO);
        next.patch_branch(more);
        next.emit_load(JvmType::Ref, 0);
        next.emit_load(JvmType::Long, 1);
        next.emit_load(JvmType::Ref, 0);
        next.emit_op_u16(op::GETFIELD, step);
        next.emit_u8(op::LADD);
        next.emit_op_u16(op::PUTFIELD, cursor);
        next.patch_branch(result);
        let element_type = MethodGen::elem_type_info(element);
        let wrapper = MethodGen::boxed_internal_name(&element_type);
        let boxed = cf.cp.add_methodref(
            &wrapper,
            "valueOf",
            &format!("({})L{wrapper};", element_type.desc),
        );
        next.emit_load(JvmType::Long, 1);
        if element != JvmType::Long {
            next.emit_u8(op::L2I);
        }
        if element == JvmType::Char {
            next.emit_u8(op::I2C);
        }
        next.emit_op_u16(op::INVOKESTATIC, boxed);
        next.emit_u8(op::ARETURN);
        cf.add_method(
            ACC_PUBLIC,
            "next",
            "()Ljava/lang/Object;",
            Some(next.finish(5, 3)),
        );
        self.entries.push(JarEntry {
            name: format!("{class}.class"),
            data: cf.to_bytes(),
        });
    }
}
