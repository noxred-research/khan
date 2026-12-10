import test from 'node:test';
import assert from 'node:assert/strict';
import {createReturnedBufferRuntime} from '../returned-buffer-runtime.mjs';
function descriptor(){
 const bytes=new Uint8Array(456),v=new DataView(bytes.buffer),u=(at,n)=>v.setUint32(at,n,true);
 for(const [at,n] of [[0,0x3254504b],[8,456],[12,7],[16,7],[20,64],[24,400]])u(at,n);v.setUint16(4,2,true);
 for(let row=0;row<7;row++){const at=64+48*row;bytes[at]=row+1;u(at+32,row===0?2:row===1?3:[3,4,6].includes(row)?1:0);u(at+36,row===2?6:row===5?1:0);if(row===3)u(at+44,3);if(row===4||row===6){u(at+40,row===4?3:5);u(at+44,2);}}
 for(let edge=0;edge<7;edge++){u(400+edge*8,edge<3?3:edge<5?4:6);u(404+edge*8,edge<3?edge:edge<6?2:5);}return bytes;
}
function setup(options={}){
 const memory=new WebAssembly.Memory({initial:2,maximum:256}),output=[];
 const runtime=createReturnedBufferRuntime({descriptor:descriptor(),memory:()=>memory,output:text=>output.push(text),observeReleases:true,...options});
 return {memory,runtime,i:runtime.imports,output};
}
function handoff(e,cells){const at=2048,v=new DataView(e.memory.buffer);cells.forEach((value,index)=>v.setBigInt64(at+index*8,BigInt(value),true));e.i.khan_returned_handoff_v2(at,BigInt(cells.length));}
function txn(e,opcode,row,token,revision,path=[],operands=[],capacity=0){
 if(opcode===1)e.i.khan_returned_record_reserve_v1(row);
 const pathBytes=path.length*4,operandAt=Math.ceil((128+pathBytes)/8)*8,resultAt=operandAt+operands.length*24,length=resultAt+capacity*32;
 const bytes=new Uint8Array(e.memory.buffer,1024,length);bytes.fill(0);const v=new DataView(bytes.buffer,bytes.byteOffset,length),u=(at,n)=>v.setUint32(at,n,true),q=(at,n)=>v.setBigInt64(at,BigInt(n),true);
 u(0,0x3258504b);v.setUint16(4,2,true);v.setUint16(6,opcode,true);u(8,length);q(16,1);u(24,row);u(28,capacity);q(32,token);q(40,revision);u(48,128);u(52,path.length);u(56,operandAt);u(60,operands.length);u(64,resultAt);
 path.forEach((value,index)=>u(128+index*4,value));operands.forEach((operand,index)=>{const at=operandAt+index*24;u(at,operand.kind??1);u(at+4,operand.row);q(at+8,operand.token);q(at+16,operand.revision??0);});
 e.i.khan_partial_owner_txn_v2(1024,BigInt(length));
 const result={token:v.getBigInt64(72,true),revision:v.getBigInt64(80,true),rows:Array.from({length:v.getUint32(104,true)},(_,index)=>({old:v.getBigInt64(resultAt+index*32+8,true),token:v.getBigInt64(resultAt+index*32+16,true)}))};
 if(opcode===1&&row===4){
  const data=new DataView(e.memory.buffer,3072,32);data.setBigInt64(0,result.token,true);data.setBigInt64(8,result.revision,true);
  for(let field=0;field<2;field++)data.setBigInt64(16+field*8,result.rows.find(r=>r.old===operands[field].token).token,true);
  e.i.khan_returned_record_sync_v1(3072,32n,row,2);
 }else if(opcode>=2&&opcode<=5&&row===4){
  const data=new DataView(e.memory.buffer,3072,32);data.setBigInt64(0,result.token,true);data.setBigInt64(8,result.revision,true);
  e.i.khan_returned_record_sync_v1(3072,32n,row,0);e.i.khan_returned_record_sync_v1(3072,32n,row,2);
 }else if(opcode===1&&row===6){
  const data=new DataView(e.memory.buffer,3072,32);data.setBigInt64(0,result.token,true);data.setBigInt64(8,result.revision,true);data.setBigInt64(16,result.rows.find(r=>r.old===operands[0].token).token,true);data.setBigInt64(24,operands[1].value,true);
  e.i.khan_returned_record_sync_v1(3072,32n,row,2);
 }else if(opcode>=2&&opcode<=5&&row===6){
  const data=new DataView(e.memory.buffer,3072,32);data.setBigInt64(0,result.token,true);data.setBigInt64(8,result.revision,true);e.i.khan_returned_record_sync_v1(3072,32n,row,0);
  if(path[0]===1&&(opcode===2||opcode===3))data.setBigInt64(24,opcode===2?0n:operands[0].value,true);
  e.i.khan_returned_record_sync_v1(3072,32n,row,2);
 }
 return result;
}
const rejected=fn=>assert.throws(fn,error=>error.code==='R106');
test('private controls differ from owners, transfer once, and authenticate generations',()=>{
 const e=setup(),owner=e.i.khan_buffer_new(1n);e.i.khan_buffer_set(owner,0n,7n);
 const view=e.i.khan_returned_borrow_v1(owner,owner,0);assert(view<0n&&owner>0n);assert.equal(e.i.khan_buffer_get(view,0n),7n);
 rejected(()=>e.i.khan_buffer_move(owner));rejected(()=>e.i.khan_buffer_drop(view,0));rejected(()=>e.i.khan_buffer_set(view,0n,9n));
 const moved=e.i.khan_returned_move_v1(view,0);assert.notEqual(moved,view);rejected(()=>e.i.khan_buffer_len(view));e.i.khan_returned_end_v1(view,1);assert.equal(e.i.khan_buffer_len(moved),1n);
 const other=setup();rejected(()=>other.i.khan_buffer_len(moved));other.runtime.dispose();
 e.i.khan_returned_end_v1(moved,0);e.i.khan_buffer_drop(owner,0);assert.equal(e.runtime.snapshot().liveViews,0);e.runtime.dispose();
});
test('batch authentication publishes no partial result and preserves caller permission',()=>{
 const e=setup(),owner=e.i.khan_buffer_new(1n),caller=e.i.khan_returned_borrow_v1(owner,owner,1),input=e.i.khan_returned_borrow_v1(caller,caller,0);
 const first=e.i.khan_returned_borrow_v1(input,input,0),second=e.i.khan_returned_borrow_v1(input,input,0);
 rejected(()=>handoff(e,[1,2,input,first,0,0,0,second,0,1,0]));assert.equal(e.runtime.snapshot().liveViews,4);
 handoff(e,[1,2,input,first,0,0,0,second,0,0,0]);assert.equal(e.runtime.snapshot().liveViews,3);rejected(()=>e.i.khan_buffer_len(input));
 e.i.khan_returned_end_v1(first,0);rejected(()=>e.i.khan_buffer_set(caller,0n,9n));e.i.khan_returned_end_v1(second,0);e.i.khan_buffer_set(caller,0n,9n);
 e.i.khan_returned_end_v1(caller,0);assert.equal(e.i.khan_buffer_get(owner,0n),9n);e.runtime.dispose();
});
test('tagged field handoff rejects malformed steps atomically and preserves original controls and storage',()=>{
 const e=setup(),left=e.i.khan_buffer_new(1n),right=e.i.khan_buffer_new(1n);
 e.i.khan_buffer_set(left,0n,7n);e.i.khan_buffer_set(right,0n,9n);
 const created=txn(e,1,4,0n,0n,[],[{row:2,token:left},{row:2,token:right}],2);
 const actualLeft=created.rows.find(row=>row.old===left).token,actualRight=created.rows.find(row=>row.old===right).token;
 const caller=e.i.khan_returned_borrow_v1(created.token,created.token,1),input=e.i.khan_returned_borrow_v1(caller,caller,0);
 const first=e.i.khan_returned_borrow_v1(input,actualLeft,0),second=e.i.khan_returned_borrow_v1(input,actualRight,0);
 const valid=[1,2,input,first,0,0,1,0,0,second,0,0,1,0,1],before=e.runtime.snapshot();
 const invalid=[];
 for(const [index,value] of [[13,1],[13,2],[13,-1],[13,(1n<<63n)-1n],[14,-1],[14,1n<<32n],[14,0]]){
  const cells=valid.slice();cells[index]=value;invalid.push(cells);
 }
 invalid.push(valid.slice(0,13),valid.slice(0,14));
 rejected(()=>e.i.khan_returned_handoff_v2(2048,262145n));
 for(const cells of invalid){
  rejected(()=>handoff(e,cells));const after=e.runtime.snapshot();
  for(const key of ['liveViews','liveRoots','liveHandles','liveBytes','recordBytes'])assert.equal(after[key],before[key]);
  assert.equal(e.i.khan_buffer_get(first,0n),7n);assert.equal(e.i.khan_buffer_get(second,0n),9n);
  rejected(()=>e.i.khan_returned_end_v1(input,0));rejected(()=>e.i.khan_returned_end_v1(caller,0));
 }
 handoff(e,valid);assert.equal(e.runtime.snapshot().liveViews,3);
 rejected(()=>e.i.khan_returned_borrow_v1(input,actualRight,0));
 assert.equal(e.i.khan_buffer_get(first,0n),7n);assert.equal(e.i.khan_buffer_get(second,0n),9n);
 e.i.khan_returned_end_v1(first,0);e.i.khan_returned_end_v1(second,0);
 const writable=e.i.khan_returned_borrow_v1(caller,actualRight,1);e.i.khan_buffer_set(writable,0n,11n);
 e.i.khan_returned_end_v1(writable,0);e.i.khan_returned_end_v1(caller,0);
 assert.equal(e.i.khan_buffer_get(actualRight,0n),11n);txn(e,6,4,created.token,created.revision);
 assert.equal(e.runtime.snapshot().liveRoots,0);assert.equal(e.runtime.snapshot().liveHandles,0);e.runtime.dispose();
});
test('handoff charges actual wire traversal and rejects work exhaustion before mutation',()=>{
 const e=setup(),owner=e.i.khan_buffer_new(1n),input=e.i.khan_returned_borrow_v1(owner,owner,0);
 const result=e.i.khan_returned_borrow_v1(input,input,0),before=e.runtime.snapshot();
 const cells=[1,1,input,result,0,0,0];handoff(e,cells);
 assert.equal(before.viewWork-e.runtime.snapshot().viewWork,before.liveViews*257+1+cells.length);
 e.i.khan_returned_end_v1(result,0);e.i.khan_buffer_drop(owner,0);e.runtime.dispose();
 const low=setup({maxViewWork:4}),initial=low.runtime.snapshot();
 assert.throws(()=>handoff(low,[0,0,0,0]),error=>error.code==='R105');
 assert.equal(low.runtime.snapshot().liveViews,initial.liveViews);low.runtime.dispose();
});
test('adopted temporary parent remains hidden until every independent child ends',()=>{
 const e=setup(),owner=e.i.khan_buffer_new(1n),parent=e.i.khan_returned_borrow_v1(owner,owner,0),a=e.i.khan_returned_borrow_v1(parent,parent,0),b=e.i.khan_returned_borrow_v1(parent,parent,0);
 e.i.khan_returned_adopt_v1(parent);rejected(()=>e.i.khan_buffer_len(parent));e.i.khan_returned_end_v1(parent,1);
 e.i.khan_returned_end_v1(a,0);assert.equal(e.runtime.snapshot().liveViews,2);assert.equal(e.i.khan_buffer_len(b),1n);rejected(()=>e.i.khan_buffer_move(owner));
 e.i.khan_returned_end_v1(b,0);assert.equal(e.runtime.snapshot().liveViews,0);e.i.khan_buffer_drop(owner,0);e.runtime.dispose();
});
test('nominal sibling replacement preserves returned left allocation and rejects stale parent revision',()=>{
 const e=setup(),left=e.i.khan_buffer_new(1n),right=e.i.khan_buffer_new(1n);e.i.khan_buffer_set(left,0n,7n);
 const created=txn(e,1,4,0n,0n,[],[{row:2,token:left},{row:2,token:right}],2),actualLeft=created.rows.find(row=>row.old===left).token;
 const view=e.i.khan_returned_borrow_v1(created.token,actualLeft,1),fresh=e.i.khan_buffer_new(1n);e.i.khan_buffer_set(fresh,0n,9n);
 const replaced=txn(e,4,4,created.token,created.revision,[1],[{row:2,token:fresh}],1),actualRight=replaced.rows.find(row=>row.old===fresh).token;
 assert.equal(replaced.token,created.token);assert.notEqual(replaced.revision,created.revision);assert.equal(e.i.khan_buffer_get(view,0n),7n);
 rejected(()=>txn(e,8,4,created.token,created.revision,[1]));rejected(()=>txn(e,6,4,replaced.token,replaced.revision));
 e.i.khan_returned_end_v1(view,0);assert.equal(e.i.khan_buffer_get(actualRight,0n),9n);txn(e,6,4,replaced.token,replaced.revision);
 assert.equal(e.runtime.snapshot().liveRoots,0);assert.equal(e.runtime.snapshot().liveViews,0);assert.equal(e.runtime.snapshot().liveHandles,0);e.runtime.dispose();
});
test('whole Text results retain lexical Unicode extents but extents cannot become returned controls',()=>{
 const e=setup(),bytes=new TextEncoder().encode('İ😀');new Uint8Array(e.memory.buffer,64,bytes.length).set(bytes);
 const owner=e.i.khan_octets_new_wasm_v1(1,64,bytes.length),whole=e.i.khan_returned_borrow_v1(owner,owner,0);
 const range=e.i.khan_octets_view_begin_v1(whole,1,2n,6n);assert.equal(e.i.khan_octets_len_v1(range,1),4n);assert.equal(e.i.khan_octets_scalar_v1(range,0n),128512n);
 rejected(()=>e.i.khan_returned_end_v1(whole,0));rejected(()=>e.i.khan_returned_borrow_v1(range,range,0));rejected(()=>e.i.khan_octets_convert_v1(owner,1));
 e.i.khan_octets_print_v1(range);assert.deepEqual(e.output,['😀']);e.i.khan_octets_view_end_v1(range);e.i.khan_returned_end_v1(whole,0);e.i.khan_octets_drop_v1(owner,1,0);e.runtime.dispose();
});
test('control reservation failure leaves no partial result and poisoning drain retires children before owners',()=>{
 const e=setup({maxViews:2}),owner=e.i.khan_buffer_new(2n),parent=e.i.khan_returned_borrow_v1(owner,owner,1),child=e.i.khan_returned_borrow_v1(parent,parent,0);
 assert.throws(()=>e.i.khan_returned_borrow_v1(parent,parent,0),error=>error.code==='R105');assert.equal(e.runtime.snapshot().liveViews,2);assert.equal(e.i.khan_buffer_len(child),2n);
 e.runtime.dispose();const state=e.runtime.snapshot();assert.equal(state.liveViews,0);assert.equal(state.liveBytes,0);assert.equal(state.liveHandles,0);assert.equal(e.runtime.releaseBytesAt(0),16);rejected(()=>e.i.khan_buffer_len(child));
});
test('inout Text controls exclude owner access without enabling Text mutation or exclusive results',()=>{
 const e=setup(),bytes=new TextEncoder().encode('abc');new Uint8Array(e.memory.buffer,64,bytes.length).set(bytes);
 const owner=e.i.khan_octets_new_wasm_v1(1,64,bytes.length),exclusive=e.i.khan_returned_borrow_v1(owner,owner,1);
 rejected(()=>e.i.khan_octets_len_v1(owner,1));assert.equal(e.i.khan_octets_len_v1(exclusive,1),3n);rejected(()=>e.i.khan_octets_convert_v1(exclusive,1));
 const shared=e.i.khan_returned_move_v1(exclusive,0);rejected(()=>e.i.khan_returned_move_v1(shared,1));e.i.khan_returned_end_v1(shared,0);e.i.khan_octets_drop_v1(owner,1,0);e.runtime.dispose();
});
test('real record writes refresh stale caller aliases and leave earlier Copy snapshots independent',()=>{
 const e=setup(),buffer=e.i.khan_buffer_new(1n),created=txn(e,1,6,0n,0n,[],[{row:2,token:buffer},{kind:0,row:5,token:0n,value:7n}],1);
 const stale=new Uint8Array(e.memory.buffer,3072,32).slice(),independent=new DataView(stale.buffer).getBigInt64(24,true);
 const view=e.i.khan_returned_borrow_v1(created.token,created.token,1),taken=txn(e,2,6,view,created.revision,[1]);
 const restored=txn(e,3,6,view,taken.revision,[1],[{kind:0,row:5,token:0n,value:9n}]);e.i.khan_returned_end_v1(view,0);
 new Uint8Array(e.memory.buffer,3072,32).set(stale);e.i.khan_returned_record_sync_v1(3072,32n,6,0);
 const current=new DataView(e.memory.buffer,3072,32);assert.equal(current.getBigInt64(24,true),9n);assert.equal(independent,7n);
 rejected(()=>e.i.khan_returned_record_sync_v1(3072,32n,6,2));txn(e,6,6,created.token,restored.revision);
 assert.equal(e.runtime.snapshot().recordBytes,0);assert.equal(e.runtime.snapshot().liveBytes,0);e.runtime.dispose();
});
