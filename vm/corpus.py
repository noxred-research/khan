"""Generated real wire images; verifier execution is exclusively in the VM crate."""
import struct,hashlib

def make_corpus(t,schema_hash):
 op={r['name']:r['opcode']for r in t['instructions']};types=t['type_tags'];H={k:i for i,k in enumerate(t['header_fields'])}
 def word(n,x=0,y=0,z=0):return[op[n],x,y,z]
 def image(words=None,regs=None,consts=None,regions=None,stack=4,output=2):
  if words is None:words=[word('CONST',0,0),word('CONST',1,1),word('ADD_U32',2,0,1),word('HALT')]
  if regs is None:regs=[types['U32']]*3
  if consts is None:consts=[[types['U32'],2],[types['U32'],3]]
  if regions is None:regions=[]
  header=[0]*32
  values={'magic':t['magic'],'format_version':1,'profile_id':1,'word_count':len(words)*4,'entry_word':0,'constant_count':len(consts),'register_count':len(regs),'stack_limit':stack,'region_count':len(regions),'quantum_limit':64,'instruction_bytes':16,'header_bytes':128,'region_bytes':32,'flags':0,'output_register':output,'reserved':0}
  for k,v in values.items():header[H[k]]=v
  header[24:32]=struct.unpack('<8I',schema_hash)
  raw=struct.pack('<'+'I'*len(header),*header)+b''.join(struct.pack('<4I',*w)for w in words)+b''.join(struct.pack('<2I',*c)for c in consts)+b''.join(struct.pack('<I',r)for r in regs)+b''.join(struct.pack('<8I',*r)for r in regions)
  return seal(raw)
 def seal(raw):
  b=bytearray(raw);b[64:96]=b'\0'*32;b[64:96]=hashlib.sha256(b).digest();return bytes(b)
 base=image();fixtures=[]
 def add(cls,raw,*,trusted=None,name=None,reseal=True):
  raw=seal(raw)if reseal else raw
  fixtures.append({'class':cls,'name':name or cls,'image_hex':raw.hex(),'trusted_digest':trusted or hashlib.sha256(raw).hexdigest()})
 def modify(raw,index,value):
  b=bytearray(raw);struct.pack_into('<I',b,index*4,value);return bytes(b)
 for cls,field,value in [('header_magic','magic',0),('format_version','format_version',2),('profile_id','profile_id',0),('header_layout','header_bytes',124),('instruction_layout','instruction_bytes',4),('reserved_header','reserved',1),('entry_target','entry_word',16)]:add(cls,modify(base,H[field],value))
 add('entry_target',modify(base,H['entry_word'],1),name='entry_mid_instruction')
 add('declaration_limits',modify(base,H['quantum_limit'],0))
 add('schema_digest',modify(base,24,0))
 add('content_digest',modify(base,16,0),reseal=False)
 add('trusted_digest',base,trusted='f'*64,reseal=False)
 add('image_length',base+b'\0',name='trailing_byte');add('image_length',base[:-1],name='truncated_byte')
 for cls,idx,val in [('opcode_domain',32,256),('unimplemented_opcode',32,op['RESERVED_UNIMPLEMENTED']),('forbidden_gpu_opcode',32,op['HOST_IMPORT']),('operand_register',33,3),('operand_constant',34,2),('operand_unused',35,1),('register_type',52,4),('constant_type',48,4)]:add(cls,modify(base,idx,val))
 add('operand_type',image(regs=[types['I32'],types['U32'],types['U32']]))
 add('boolean_bits',image(words=[word('CONST',0,0),word('HALT')],regs=[types['Bool']],consts=[[types['Bool'],2]],output=0))
 add('jump_target',image(words=[word('JUMP',4)],regs=[],consts=[],output=0xffffffff))
 add('jump_target',image(words=[word('JUMP',1)],regs=[],consts=[],output=0xffffffff),name='jump_mid_instruction')
 add('stack_underflow',image(words=[word('POP',0),word('HALT')],regs=[types['U32']],consts=[],output=0))
 add('stack_overflow',image(words=[word('PUSH',0),word('PUSH',0),word('HALT')],regs=[types['U32']],consts=[],stack=1,output=0))
 add('stack_merge_depth',image(words=[word('BR_FALSE',0,12),word('PUSH',1),word('JUMP',16),word('NOP'),word('HALT')],regs=[types['Bool'],types['U32']],consts=[],output=1))
 add('stack_merge_type',image(words=[word('BR_FALSE',0,12),word('PUSH',1),word('JUMP',16),word('PUSH',0),word('HALT')],regs=[types['Bool'],types['U32']],consts=[],output=1))
 def region_case(row):return image(words=[word('NOP'),word('HALT')],regs=[],consts=[],regions=row,output=0xffffffff)
 add('region_class',region_case([[4,2,0,1,0,0,1,0]]))
 add('region_rights',region_case([[1,2,0,1,0,0,3,0]]))
 add('region_bounds',region_case([[2,2,0,2,0,2,3,0]]))
 add('region_overlap',region_case([[2,2,0,2,1,2,3,0],[2,2,1,2,1,2,3,0]]))
 store=[word('CONST',0,0),word('CONST',1,1),word('STORE_U32',0,0,1),word('HALT')]
 add('write_readonly',image(words=store,regs=[2,2],regions=[[1,2,0,1,0,0,1,0]],output=0))
 add('write_nonatomic',image(words=store,regs=[2,2],regions=[[3,2,0,1,0,0,4,0]],output=0))
 add('verifier_work',image(words=[word('PUSH',0)]*64+[word('NOP')]*1100+[word('HALT')],regs=[2],consts=[],stack=64,output=0))
 assert set(t['malformed_classes'])=={r['class']for r in fixtures}
 return {'format':'actual-encoded-common-vm-malformed-v1','schema_digest':schema_hash.hex(),'good_image_hex':base.hex(),'good_trusted_digest':hashlib.sha256(base).hexdigest(),'fixtures':fixtures,'oracle':'named reject class; runtime semantic expected results maintained outside generator'}
