/** Instance-private authoritative record payloads. Issuer receipts, not these bytes,
 * authorize updates. Returned controls never become owners or public memory views. */
export function createReturnedRecordStorage({descriptor,roots,leaves,nextRootSlot,currentRoot,retiredRoot,memory,controlTarget,charge,limit,check,maxBytes,leafBytes,begin,end}){
 const cells=new Array(roots.length).fill(null),offsets=new Array(descriptor.types.length);
 let allocated=0,pending=null;
 const prefix=(a,b)=>a.length<=b.length&&a.every((value,index)=>value===b[index]);
 const geometry=descriptor.types.length*40+roots.length*32+descriptor.types.reduce((n,t)=>n+t.children.length*8,0)+1024;
 limit(geometry<=1048576,'returned record geometry budget exhausted');
 for(let row=0;row<offsets.length;row++){
  const type=descriptor.types[row];let bytes=0;const fields=[];
  for(const child of type.children){const shape=descriptor.types[child];bytes=Math.ceil(bytes/shape.alignment)*shape.alignment;fields.push(bytes+(type.owned?16:0));bytes+=shape.bytes;}
  offsets[row]=Object.freeze(fields);
 }
 const kind=row=>{const t=descriptor.types[row];return t.primitive===6||t.rowKind>=2?1:t.owned?2:0;};
 function liveBytes(){let bytes=0;for(const cell of cells)if(cell?.initialized)bytes+=cell.bytes.length;return bytes;}
 function reserve(row){
  begin();try{
   check(Number.isInteger(row)&&row>=0&&row<descriptor.types.length&&kind(row)===2,'invalid record reservation descriptor');
   const slot=nextRootSlot(),size=descriptor.types[row].bytes;charge(size+1);
   limit(Number.isInteger(slot)&&slot>=0&&slot<cells.length,'record root capacity exhausted');
   check(!roots[slot],'record slot is not free');
   limit(size<=maxBytes-leafBytes()-liveBytes(),'record payload heap budget exhausted');
   const old=cells[slot];limit(allocated-(old?.bytes.length??0)+size<=16777216,'record cache budget exhausted');
   let bytes;try{bytes=new Uint8Array(size);}catch{limit(false,'record payload reservation failed');}
   cells[slot]={row,bytes,initialized:false};allocated=allocated-(old?.bytes.length??0)+size;
  }finally{end();}
 }
 function preparePublication(slot,authority,row,path){return {slot,authority,row,path:path.slice()};}
 function publication(receipt){pending=receipt;}
 function retire(slot){const old=cells[slot];if(old)allocated-=old.bytes.length;cells[slot]=null;if(pending?.slot===slot)pending=null;}
 function member(root,field,row){
  charge(1);const ref=root.children.get(field),expected=kind(row);check(ref&&ref.kind===expected,'missing record member');
  const value=expected===2?roots[ref.slot]:leaves[ref.slot];check(value&&value.parent===root.slot&&value.field===field&&value.descriptor===row,'record member identity mismatch');return value;
 }
 function present(root,field){for(const fact of root.facts){charge(fact.path.length+1);if(!fact.present&&prefix(fact.path,[field]))return false;}return true;}
 const q=(bytes,at)=>new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength).getBigInt64(at,true);
 const w=(bytes,at,value)=>new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength).setBigInt64(at,value,true);
 function refresh(root,bytes,depth){
  check(depth<=256,'record refresh depth exhausted');const cell=cells[root.slot],row=root.descriptor,type=descriptor.types[row];
  check(cell?.initialized&&cell.row===row&&bytes.length===type.bytes,'missing authoritative record payload');charge(bytes.length);bytes.set(cell.bytes);w(bytes,0,root.token);w(bytes,8,root.revision);
  for(let field=0;field<type.children.length;field++){
   const child=type.children[field],family=kind(child);if(family===0)continue;
   const at=offsets[row][field],size=descriptor.types[child].bytes,selected=bytes.subarray(at,at+size);
   if(!present(root,field)){selected.fill(0);continue;}
   const value=member(root,field,child);if(family===2)refresh(value,selected,depth+1);else w(bytes,at,value.token);
  }
 }
 function validate(root,row,bytes,offset,plan,depth){
  check(depth<=256,'record publication depth exhausted');const type=descriptor.types[row],cell=cells[root.slot];
  check(root.descriptor===row&&bytes.length===type.bytes&&q(bytes,0)===root.token&&q(bytes,8)===root.revision&&cell?.row===row&&cell.bytes.length===bytes.length,'record publication identity mismatch');
  limit(plan.length<4096,'record publication plan exhausted');charge(bytes.length);plan.push({slot:root.slot,source:bytes});
  for(let field=0;field<type.children.length;field++){
   const child=type.children[field],family=kind(child);if(family===0)continue;
   const at=offsets[row][field],size=descriptor.types[child].bytes,selected=bytes.subarray(at,at+size);
   if(!present(root,field)){check(selected.every(byte=>byte===0),'record hole contains hidden ownership');continue;}
   const value=member(root,field,child);if(family===2)validate(value,child,selected,offset+at,plan,depth+1);else check(q(bytes,at)===value.token,'record leaf generation mismatch');
  }
 }
 function compareCopy(root,row,bytes,old,scope,depth){
  check(depth<=256,'record comparison depth exhausted');if(scope?.length===0)return;
  const type=descriptor.types[row];charge(bytes.length+1);
  if(type.rowKind!==1){if(kind(row)!==0)return;check(type.primitive===3?(bytes[0]&1)===(old[0]&1):bytes.every((value,index)=>value===old[index]),'record publication changes protected Copy field');return;}
  for(let field=0;field<type.children.length;field++){
   const child=type.children[field],at=offsets[row][field],size=descriptor.types[child].bytes,selected=scope?.[0]===field?scope.slice(1):null;
   if(selected?.length===0)continue;
   if(kind(child)===2){if(!present(root,field))continue;const value=member(root,field,child),cell=cells[value.slot];check(cell?.initialized,'missing protected record payload');compareCopy(value,child,bytes.subarray(at,at+size),cell.bytes,selected,depth+1);}
   else if(kind(child)===0)compareCopy(root,child,bytes.subarray(at,at+size),old.subarray(at,at+size),selected,depth+1);
  }
 }
 function sync(pointer,length,row,mode){
  begin();try{
   check(Number.isInteger(pointer)&&pointer>=0&&pointer<=0xffffffff&&pointer%8===0,'invalid record payload pointer');
   check(typeof length==='bigint'&&length>=16n&&length<=4096n&&Number.isInteger(row)&&row>=0&&row<descriptor.types.length&&kind(row)===2&&(mode===0||mode===1||mode===2),'invalid record sync geometry');
   const m=memory();check(m instanceof WebAssembly.Memory&&!(typeof SharedArrayBuffer!=='undefined'&&m.buffer instanceof SharedArrayBuffer),'invalid record sync memory');
   const size=Number(length);check(size===descriptor.types[row].bytes&&pointer<=m.buffer.byteLength&&size<=m.buffer.byteLength-pointer,'record payload outside memory');
   const bytes=new Uint8Array(m.buffer,pointer,size),token=q(bytes,0),target=token<0n?controlTarget(token):token;
   if(mode===1&&token>0n&&retiredRoot(token,row))return;
   const root=currentRoot(target,row);
   if(mode===2){
    check(pending?.slot===root.slot&&pending.authority===token&&pending.row===row,'missing issuer record publication receipt');
    const plan=[];w(bytes,0,target);validate(root,row,bytes,0,plan,0);
    if(pending.path.length){const cell=cells[root.slot];check(cell?.initialized,'missing previous record payload');compareCopy(root,row,bytes,cell.bytes,pending.path,0);}
    // All allocation, identity, extent, work and protected-field checks precede commit.
    check(m.buffer===memory().buffer,'record scratch memory changed during preflight');
    for(let index=0;index<plan.length;index++){const item=plan[index],cell=cells[item.slot];cell.bytes.set(item.source);cell.initialized=true;}
    pending=null;
   }else refresh(root,bytes,0);
   w(bytes,0,token);
  }finally{end();}
 }
 function drain(){for(let slot=0;slot<cells.length;slot++)cells[slot]=null;allocated=0;pending=null;}
 function reserved(slot,row){return cells[slot]?.row===row&&cells[slot].bytes.length===descriptor.types[row].bytes;}
 return Object.freeze({reserve,sync,preparePublication,publication,retire,drain,reserved,liveBytes});
}
