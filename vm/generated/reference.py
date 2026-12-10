# Generated from schema/instructions.json; expected semantic goldens are independent.
import sys
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from reference_runtime import ReferenceContext, main
SCHEMA_SHA256='d7bb53e2415d4ba449ee1daaf9d3540c82e072826dec73bf8691ac88cb78db9b'
DISPATCH={}
def op_NOP(ctx, word):
    ctx.execute_operation('nop', 'Any', word, False)
DISPATCH[0]=op_NOP
def op_HALT(ctx, word):
    ctx.execute_operation('halt', 'Any', word, False)
DISPATCH[1]=op_HALT
def op_CONST(ctx, word):
    ctx.execute_operation('constant', 'Any', word, False)
DISPATCH[2]=op_CONST
def op_MOV(ctx, word):
    ctx.execute_operation('move', 'Any', word, False)
DISPATCH[3]=op_MOV
def op_PUSH(ctx, word):
    ctx.execute_operation('push', 'Any', word, False)
DISPATCH[4]=op_PUSH
def op_POP(ctx, word):
    ctx.execute_operation('pop', 'Any', word, False)
DISPATCH[5]=op_POP
def op_JUMP(ctx, word):
    ctx.execute_operation('jump', 'Any', word, False)
DISPATCH[6]=op_JUMP
def op_BR_FALSE(ctx, word):
    ctx.execute_operation('branch_false', 'Any', word, False)
DISPATCH[7]=op_BR_FALSE
def op_ADD_I32(ctx, word):
    ctx.execute_operation('add', 'I32', word, True)
DISPATCH[8]=op_ADD_I32
def op_ADD_U32(ctx, word):
    ctx.execute_operation('add', 'U32', word, True)
DISPATCH[9]=op_ADD_U32
def op_SUB_I32(ctx, word):
    ctx.execute_operation('sub', 'I32', word, True)
DISPATCH[10]=op_SUB_I32
def op_SUB_U32(ctx, word):
    ctx.execute_operation('sub', 'U32', word, True)
DISPATCH[11]=op_SUB_U32
def op_MUL_I32(ctx, word):
    ctx.execute_operation('mul', 'I32', word, True)
DISPATCH[12]=op_MUL_I32
def op_MUL_U32(ctx, word):
    ctx.execute_operation('mul', 'U32', word, True)
DISPATCH[13]=op_MUL_U32
def op_DIV_I32(ctx, word):
    ctx.execute_operation('div', 'I32', word, True)
DISPATCH[14]=op_DIV_I32
def op_DIV_U32(ctx, word):
    ctx.execute_operation('div', 'U32', word, True)
DISPATCH[15]=op_DIV_U32
def op_REM_I32(ctx, word):
    ctx.execute_operation('rem', 'I32', word, True)
DISPATCH[16]=op_REM_I32
def op_REM_U32(ctx, word):
    ctx.execute_operation('rem', 'U32', word, True)
DISPATCH[17]=op_REM_U32
def op_SHL_I32(ctx, word):
    ctx.execute_operation('shl', 'I32', word, True)
DISPATCH[18]=op_SHL_I32
def op_SHL_U32(ctx, word):
    ctx.execute_operation('shl', 'U32', word, True)
DISPATCH[19]=op_SHL_U32
def op_SHR_I32(ctx, word):
    ctx.execute_operation('shr', 'I32', word, True)
DISPATCH[20]=op_SHR_I32
def op_SHR_U32(ctx, word):
    ctx.execute_operation('shr', 'U32', word, True)
DISPATCH[21]=op_SHR_U32
def op_BIT_AND_I32(ctx, word):
    ctx.execute_operation('bit_and', 'I32', word, True)
DISPATCH[22]=op_BIT_AND_I32
def op_BIT_AND_U32(ctx, word):
    ctx.execute_operation('bit_and', 'U32', word, True)
DISPATCH[23]=op_BIT_AND_U32
def op_BIT_OR_I32(ctx, word):
    ctx.execute_operation('bit_or', 'I32', word, True)
DISPATCH[24]=op_BIT_OR_I32
def op_BIT_OR_U32(ctx, word):
    ctx.execute_operation('bit_or', 'U32', word, True)
DISPATCH[25]=op_BIT_OR_U32
def op_BIT_XOR_I32(ctx, word):
    ctx.execute_operation('bit_xor', 'I32', word, True)
DISPATCH[26]=op_BIT_XOR_I32
def op_BIT_XOR_U32(ctx, word):
    ctx.execute_operation('bit_xor', 'U32', word, True)
DISPATCH[27]=op_BIT_XOR_U32
def op_EQ_I32(ctx, word):
    ctx.execute_operation('eq', 'I32', word, True)
DISPATCH[28]=op_EQ_I32
def op_EQ_U32(ctx, word):
    ctx.execute_operation('eq', 'U32', word, True)
DISPATCH[29]=op_EQ_U32
def op_LT_I32(ctx, word):
    ctx.execute_operation('lt', 'I32', word, True)
DISPATCH[30]=op_LT_I32
def op_LT_U32(ctx, word):
    ctx.execute_operation('lt', 'U32', word, True)
DISPATCH[31]=op_LT_U32
def op_NEG_I32(ctx, word):
    ctx.execute_operation('neg', 'I32', word, True)
DISPATCH[32]=op_NEG_I32
def op_NEG_U32(ctx, word):
    ctx.execute_operation('neg', 'U32', word, True)
DISPATCH[33]=op_NEG_U32
def op_BIT_NOT_I32(ctx, word):
    ctx.execute_operation('bit_not', 'I32', word, True)
DISPATCH[34]=op_BIT_NOT_I32
def op_BIT_NOT_U32(ctx, word):
    ctx.execute_operation('bit_not', 'U32', word, True)
DISPATCH[35]=op_BIT_NOT_U32
def op_AND_Bool(ctx, word):
    ctx.execute_operation('and', 'Bool', word, True)
DISPATCH[36]=op_AND_Bool
def op_OR_Bool(ctx, word):
    ctx.execute_operation('or', 'Bool', word, True)
DISPATCH[37]=op_OR_Bool
def op_EQ_Bool(ctx, word):
    ctx.execute_operation('eq', 'Bool', word, True)
DISPATCH[38]=op_EQ_Bool
def op_NOT_Bool(ctx, word):
    ctx.execute_operation('not', 'Bool', word, True)
DISPATCH[39]=op_NOT_Bool
def op_ROTL_U32(ctx, word):
    ctx.execute_operation('rotl', 'U32', word, True)
DISPATCH[40]=op_ROTL_U32
def op_ROTR_U32(ctx, word):
    ctx.execute_operation('rotr', 'U32', word, True)
DISPATCH[41]=op_ROTR_U32
def op_LOAD_I32(ctx, word):
    ctx.execute_operation('load', 'I32', word, False)
DISPATCH[42]=op_LOAD_I32
def op_STORE_I32(ctx, word):
    ctx.execute_operation('store', 'I32', word, False)
DISPATCH[43]=op_STORE_I32
def op_LOAD_U32(ctx, word):
    ctx.execute_operation('load', 'U32', word, False)
DISPATCH[44]=op_LOAD_U32
def op_STORE_U32(ctx, word):
    ctx.execute_operation('store', 'U32', word, False)
DISPATCH[45]=op_STORE_U32
def op_ATOMIC_ADD_U32(ctx, word):
    ctx.execute_operation('atomic_add', 'U32', word, False)
DISPATCH[46]=op_ATOMIC_ADD_U32
def op_LANE_ID(ctx, word):
    ctx.execute_operation('lane_id', 'U32', word, False)
DISPATCH[47]=op_LANE_ID
def op_TRAP(ctx, word):
    ctx.execute_operation('trap', 'Any', word, False)
DISPATCH[48]=op_TRAP
def op_CALL(ctx, word):
    ctx.execute_operation('unsupported', 'Any', word, False)
DISPATCH[49]=op_CALL
def op_RET(ctx, word):
    ctx.execute_operation('unsupported', 'Any', word, False)
DISPATCH[50]=op_RET
def op_HOST_IMPORT(ctx, word):
    ctx.execute_operation('unsupported', 'Any', word, False)
DISPATCH[51]=op_HOST_IMPORT
def op_RESERVED_UNIMPLEMENTED(ctx, word):
    ctx.execute_operation('unsupported', 'Any', word, False)
DISPATCH[52]=op_RESERVED_UNIMPLEMENTED
if __name__ == "__main__": main(DISPATCH, SCHEMA_SHA256)
