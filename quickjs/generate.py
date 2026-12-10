#!/usr/bin/env python3
"""Generate direct QuickJS wrappers from the compiler's scalar C header.

The compiler-produced header and LLVM are trusted, jointly generated inputs.
No runtime symbol lookup, bytecode loader or aggregate native ABI is exposed.
"""
import re

TYPES = {"int32_t", "int64_t", "float", "double", "uint32_t"}
DECL = re.compile(r"(void|int32_t|int64_t|float|double|uint32_t) ([A-Za-z][A-Za-z0-9_]*)\(([^;{}]*)\);")
ARG = re.compile(r"(int32_t|int64_t|float|double|uint32_t) (\*?)(k_arg|k_out)([0-9]+)")
GUARD = re.compile(
    r"#ifndef KHAN_C_SYMBOL_(?P<name>[A-Za-z][A-Za-z0-9_]*)\n"
    r"#define KHAN_C_SYMBOL_(?P=name) (?P<id>0x[0-9a-f]{16}ULL)\n"
    r"#elif KHAN_C_SYMBOL_(?P=name) != (?P=id)\n"
    r'#error "conflicting generated interface for (?P=name)"\n'
    r"#endif\n")


def interfaces(header):
    start = header.index("/* Khan exports:")
    end = header.index("#ifdef __cplusplus", start)
    section = header[start:end]
    result = []
    for declaration in DECL.finditer(section):
        returned, name, arguments = declaration.groups()
        if not re.fullmatch(r"api_[A-Za-z][A-Za-z0-9_]*", name):
            raise ValueError("KQ_EXPORT_NAMESPACE: native exports require the api_ prefix")
        inputs, outputs = [], []
        if arguments != "void":
            for argument in arguments.split(", "):
                match = ARG.fullmatch(argument)
                if not match:
                    raise ValueError("unsupported compiler scalar declaration")
                kind, pointer, direction, index = match.groups()
                target = outputs if direction == "k_out" else inputs
                if bool(pointer) != (direction == "k_out") or int(index) != len(target):
                    raise ValueError("noncanonical compiler scalar argument")
                if direction == "k_arg" and outputs:
                    raise ValueError("input after output")
                target.append(kind)
        if returned != "void":
            if outputs:
                raise ValueError("scalar return and output pointers cannot mix")
            outputs = [returned]
        if len(inputs) > 64 or len(outputs) > 16:
            raise ValueError("compiler C interface exceeds bridge bounds")
        result.append((name, inputs, outputs))
    if not result or len(result) > 128 or len({r[0] for r in result}) != len(result):
        raise ValueError("invalid compiler export selection")
    # Never silently skip an unfamiliar declaration or admit header imports.
    # The compiler precedes each export with one exact identity guard block;
    # each must name a declared export once and repeat one 64-bit constant.
    # Any other residue is rejected.
    remainder = DECL.sub("", section)
    guarded = set()
    for guard in GUARD.finditer(remainder):
        if guard["name"] in guarded:
            raise ValueError("duplicate compiler export identity guard")
        guarded.add(guard["name"])
    remainder = GUARD.sub("", remainder)
    if guarded != {r[0] for r in result}:
        raise ValueError("compiler export identity guards do not match declarations")
    remainder = re.sub(r"/\*.*?\*/", "", remainder, flags=re.S)
    if remainder.strip():
        raise ValueError("unrecognized compiler C export header content")
    return result


def check_native_authorities(llvm, selected):
    definitions = set()
    public = set()
    for prefix, name in re.findall(r"^define\b([^\n]*?)@([A-Za-z0-9_.]+)\(", llvm, re.M):
        definitions.add(name)
        if not re.search(r"\binternal\b", prefix):
            public.add(name)
    if public != {name for name, _, _ in selected}:
        raise ValueError("KQ_EXPORT_NAMESPACE: public native definitions must exactly match admitted api_ exports")
    safe = {"khan_fail", "llvm.trunc.f32", "llvm.trunc.f64", "llvm.fabs.f64"}
    for line in llvm.splitlines():
        if re.match(r"^\s*(?:%[-A-Za-z0-9_.]+\s*=\s*)?(?:(?:tail|musttail|notail)\s+)?(?:call|invoke|callbr)\s", line):
            match = re.search(r"\bcall\b[^@\n]*@([A-Za-z0-9_.]+)\(", line)
            if not match or match[1] not in definitions | safe:
                raise ValueError("KQ_NATIVE_AUTHORITY: native imports, resources and I/O are denied")
    if "target triple" in llvm and not re.search(r'target triple = "(x86_64|aarch64)-', llvm):
        raise ValueError("unsupported native profile")


def generate(header, llvm):
    selected = interfaces(header)
    check_native_authorities(llvm, selected)
    lines = ['/* Generated from actual Khan compiler C declarations. */',
             '#include "bridge.h"', '#include "exports.h"', '#include <math.h>']
    conversion = {"int32_t": "kq_i32", "int64_t": "kq_i64", "uint32_t": "kq_bool"}
    js = {"int32_t": "JS_NewInt32", "int64_t": "JS_NewBigInt64",
          "uint32_t": "JS_NewBool", "float": "JS_NewFloat64", "double": "JS_NewFloat64"}
    for index, (name, inputs, outputs) in enumerate(selected):
        lines += [f'static JSValue call_{index}(JSContext *ctx, int argc, JSValueConst *argv) {{',
                  '    (void)argv;', '    if (kq_callback_begin(ctx)) return JS_EXCEPTION;',
                  '    JSValue result = JS_EXCEPTION;',
                  f'    if (argc != {len(inputs)}) {{ JS_ThrowTypeError(ctx,"KQ_ARGUMENTS: {name}"); goto done; }}']
        for i, kind in enumerate(inputs):
            if kind in {"float", "double"}:
                lines += [f'    double converted_{i};',
                          f'    if (kq_number(ctx,argv[{i}],&converted_{i},{int(kind == "float")})) goto done;',
                          f'    {kind} arg_{i} = ({kind})converted_{i};']
            else:
                lines += [f'    {kind} arg_{i};', f'    if ({conversion[kind]}(ctx,argv[{i}],&arg_{i})) goto done;']
        args = [f'arg_{i}' for i in range(len(inputs))]
        for i, kind in enumerate(outputs):
            lines.append(f'    {kind} out_{i} = 0;')
        if len(outputs) > 1:
            args += [f'&out_{i}' for i in range(len(outputs))]
        call = f'{name}({", ".join(args)})'
        lines.append(f'    {"out_0 = " if len(outputs) == 1 else ""}{call};')
        for i, kind in enumerate(outputs):
            if kind in {"float", "double"}:
                lines.append(f'    if (!isfinite(out_{i})) {{ JS_ThrowRangeError(ctx,"KQ_FLOAT_RESULT: nonfinite native result"); goto done; }}')
        if len(outputs) == 1:
            lines.append(f'    result = {js[outputs[0]]}(ctx,out_0);')
        elif not outputs:
            lines.append('    result = JS_UNDEFINED;')
        else:
            lines.append('    result = JS_NewArray(ctx);')
            lines.append('    if (JS_IsException(result)) goto done;')
            for i, kind in enumerate(outputs):
                lines.append(f'    JSValue value_{i} = {js[kind]}(ctx,out_{i});')
                lines.append(f'    if (JS_IsException(value_{i}) || JS_DefinePropertyValueUint32(ctx,result,{i},value_{i},JS_PROP_C_W_E) < 0) {{ JS_FreeValue(ctx,result); result=JS_EXCEPTION; goto done; }}')
        lines += ['done:', '    kq_callback_end(ctx);', '    return result;', '}']
    lines.append('const KQExport kq_exports[] = {')
    for index, (name, inputs, outputs) in enumerate(selected):
        map_allowed = inputs == ["int64_t"] and outputs == ["int64_t"]
        lines.append(f'    {{"{name}",call_{index},{int(map_allowed)}}},')
    lines += ['};', 'const size_t kq_export_count = sizeof(kq_exports)/sizeof(kq_exports[0]);', '']
    return "\n".join(lines), [{"symbol": name, "inputs": inputs, "outputs": outputs}
                               for name, inputs, outputs in selected]
