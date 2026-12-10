import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createBufferRuntime} from '../buffer-runtime.mjs';

function fixture() {
  const memory = new WebAssembly.Memory({initial:1,maximum:2});
  const runtime = createBufferRuntime({maxResourceBytes:128,maxResourceHandles:4,
    owningRecords:true,memory:()=>memory});
  return {memory,runtime,env:runtime.imports};
}
function scratch(memory,tokens,offset=16) {
  const view=new DataView(memory.buffer);
  tokens.forEach((token,i)=>view.setBigInt64(offset+i*8,token,true));
  return ()=>tokens.map((_,i)=>new DataView(memory.buffer).getBigInt64(offset+i*8,true));
}

test('owning batch atomically rekeys leaf order into one reverse-field destruction event',()=>{
  const {runtime,env,memory}=fixture();
  const right=env.khan_buffer_new(2n),surrounding=env.khan_buffer_new(3n),left=env.khan_buffer_new(1n);
  env.khan_buffer_set(left,0n,7n);
  const read=scratch(memory,[left,right]);
  env.khan_owning_record_rekey_v1(16,2n);
  const moved=read();assert.notEqual(moved[0],left);assert.notEqual(moved[1],right);
  assert.equal(env.khan_buffer_get(moved[0],0n),7n);
  for(const old of [left,right])assert.throws(()=>env.khan_buffer_len(old),{code:'R106'});
  env.khan_buffer_drop(left,1);env.khan_buffer_drop(right,1);
  assert.deepEqual(runtime.dispose(),[16,8,24]);
  assert.deepEqual(runtime.snapshot(),{state:'disposed',liveBytes:0,liveHandles:0});
  assert.deepEqual(runtime.dispose(),[]);assert.ok(surrounding>0n);
});

test('second-leaf stale, duplicate and cross-instance failures preserve tokens and scratch',()=>{
  for(const kind of ['stale','duplicate','foreign','future']){
    const {runtime,env,memory}=fixture();const foreign=fixture();
    const first=env.khan_buffer_new(1n),second=env.khan_buffer_new(2n);
    env.khan_buffer_set(first,0n,17n);
    let bad=second;
    if(kind==='stale'){env.khan_buffer_drop(second,0);}
    if(kind==='duplicate')bad=first;
    if(kind==='foreign')bad=foreign.env.khan_buffer_new(2n);
    if(kind==='future')bad=second+1n;
    const read=scratch(memory,[first,bad]),before=runtime.snapshot();
    assert.throws(()=>env.khan_owning_record_rekey_v1(16,2n),{code:'R106'});
    assert.deepEqual(runtime.snapshot(),before);assert.deepEqual(read(),[first,bad]);
    assert.equal(env.khan_buffer_get(first,0n),17n);
    runtime.dispose();foreign.runtime.dispose();
  }
});

test('batch scratch validates count, i32 address, alignment and current memory bounds before effects',()=>{
  const {runtime,env,memory}=fixture();const token=env.khan_buffer_new(1n);
  const read=scratch(memory,[token]);const before=runtime.snapshot();
  for(const [address,count] of [[16,-1n],[16,4097n],[16,2],[17,1n],[-8,1n],[2**32,1n],[65528,2n],[NaN,1n]]){
    assert.throws(()=>env.khan_owning_record_rekey_v1(address,count));
    assert.deepEqual(runtime.snapshot(),before);assert.deepEqual(read(),[token]);
  }
  memory.grow(1);const fresh=scratch(memory,[token],65536);
  env.khan_owning_record_rekey_v1(65536,1n);assert.notEqual(fresh()[0],token);
  assert.equal(env.khan_buffer_len(fresh()[0]),1n);runtime.dispose();
});

test('legacy buffer runtime does not install the owning-record batch import',()=>{
  const runtime=createBufferRuntime({maxResourceBytes:8,maxResourceHandles:1});
  assert.equal(runtime.imports.khan_owning_record_rekey_v1,undefined);runtime.dispose();
});

test('reservation failure on second staged leaf preserves the entire heap and sequence',()=>{
  const {runtime,env,memory}=fixture();
  const first=env.khan_buffer_new(1n),second=env.khan_buffer_new(2n);
  const read=scratch(memory,[first,second]),before=runtime.snapshot();
  const original=Map.prototype.set;let insertions=0;
  Map.prototype.set=function(...args){
    if(++insertions===4)throw new Error('injected second staged leaf allocation failure');
    return original.apply(this,args);
  };
  try {assert.throws(()=>env.khan_owning_record_rekey_v1(16,2n),{code:'R105'});}
  finally {Map.prototype.set=original;}
  assert.equal(insertions,4);assert.deepEqual(read(),[first,second]);
  assert.deepEqual(runtime.snapshot(),before);
  assert.equal(env.khan_buffer_len(first),1n);assert.equal(env.khan_buffer_len(second),2n);
  assert.equal(env.khan_buffer_new(0n),second+1n);
  runtime.dispose();
});
