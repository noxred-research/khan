#!/usr/bin/env python3
"""Export real local example evidence; this is never a qualified release bundle."""
from pathlib import Path
import argparse,hashlib,json,re,subprocess,sys,os,stat
try:
 from docgraph import capture_doc_sources,read_frozen_file
except ModuleNotFoundError:
 from khan.tools.docgraph import capture_doc_sources,read_frozen_file
CORE=Path(__file__).resolve().parents[1]
ROOT=CORE
def digest(data):return hashlib.sha256(data).hexdigest()
def run(args):
 result=subprocess.run(args,cwd=ROOT,capture_output=True,text=True,timeout=120)
 if result.returncode:raise RuntimeError(f'command failed ({result.returncode}): {args}\n{result.stderr}')
 return result.stdout
# The source-only format uses Unicode scalar values without normalization. Its
# identity bytes are compact JSON encoded as UTF-8, in Unicode codepoint order.
SOURCE_FILE_LIMIT=4194304
SOURCE_TOTAL_LIMIT=20971520
SOURCE_COUNT_LIMIT=4096
SOURCE_ENTRY_LIMIT=16384
SOURCE_JSON_LIMIT=1048576
def inventory_path(value):
 if not isinstance(value,str) or len(value)>240 or not value.startswith('khan/') or re.search(r'[\\\x00-\x1f\x7f?#%]',value) or any(part in ('','.','..')for part in value.split('/')):raise ValueError('invalid compiler inventory path')
 try:raw=value.encode('utf8','strict')
 except UnicodeEncodeError as error:raise ValueError('compiler inventory path requires Unicode scalars')from error
 if len(raw)>240:raise ValueError('compiler inventory path byte budget exceeded')
 return value
def inventory_bytes(rows,*,local_source_v2=False):
 # Preserve the established schema1 ASCII-escaped identity encoding exactly.
 if not local_source_v2:return json.dumps(rows,sort_keys=True,separators=(',',':')).encode('utf8')
 if not isinstance(rows,list) or not 0<len(rows)<=SOURCE_COUNT_LIMIT:raise ValueError('compiler source inventory count budget exceeded')
 previous='';fragments=[];total=2
 for row in rows:
  if not isinstance(row,dict) or set(row)!= {'path','sha256'} or not isinstance(row['sha256'],str) or not re.fullmatch('[a-f0-9]{64}',row['sha256']):raise ValueError('invalid compiler inventory row')
  path=inventory_path(row['path'])
  if path<=previous:raise ValueError('compiler inventory requires codepoint-sorted unique paths')
  previous=path
  raw=json.dumps(row,sort_keys=True,separators=(',',':'),ensure_ascii=False).encode('utf8')
  total+=len(raw)+(1 if fragments else 0)
  if total>SOURCE_JSON_LIMIT:raise ValueError('compiler inventory JSON byte budget exceeded')
  fragments.append(raw)
 return b'['+b','.join(fragments)+b']'
def source_stamp(info):return (info.st_dev,info.st_ino,info.st_mode,info.st_size,info.st_mtime_ns,info.st_ctime_ns)
def _optional_dependency_info(parent,name):
 # Missing declared pins are legitimate in minimal compiler-only source trees.
 # Other storage failures propagate; in particular symlinks are never followed.
 try:return os.stat(name,dir_fd=parent,follow_symlinks=False)
 except FileNotFoundError:return None
def _capture_dependency_pins(anchor,add,directory_flags):
 # Old inventories are never retroactively expanded when deriving a bundle.
 if _optional_dependency_info(anchor,'hip-abi-inputs.json') is not None:add(anchor,'hip-abi-inputs.json','khan/hip-abi-inputs.json')
 info=_optional_dependency_info(anchor,'bootstrap')
 if info is None:return
 if not stat.S_ISDIR(info.st_mode):raise ValueError('compiler dependency directory symlink forbidden')
 bootstrap=os.open('bootstrap',directory_flags,dir_fd=anchor)
 try:
  if source_stamp(os.fstat(bootstrap))!=source_stamp(info):raise ValueError('compiler dependency directory changed during open')
  if _optional_dependency_info(bootstrap,'pins.json') is not None:add(bootstrap,'pins.json','khan/bootstrap/pins.json')
  if source_stamp(os.fstat(bootstrap))!=source_stamp(info) or source_stamp(os.stat('bootstrap',dir_fd=anchor,follow_symlinks=False))!=source_stamp(info):raise ValueError('compiler dependency directory changed during scan')
 finally:os.close(bootstrap)
def sources(*,local_source_v2=False,captured=None):
 # Anchor all opens to already-open directories. Never resolve or follow a
 # source-directory or file symlink, including during a concurrent replacement.
 directory_flags=os.O_RDONLY|os.O_DIRECTORY|os.O_NOFOLLOW
 file_flags=os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK
 result=[];total=0;entries=0
 def add(parent,name,label):
  nonlocal total
  if len(result)>=SOURCE_COUNT_LIMIT:raise ValueError('compiler source inventory count budget exceeded')
  if local_source_v2:inventory_path(label)
  original=os.stat(name,dir_fd=parent,follow_symlinks=False)
  if not stat.S_ISREG(original.st_mode) or original.st_size>SOURCE_FILE_LIMIT or total+original.st_size>SOURCE_TOTAL_LIMIT:raise ValueError('compiler source requires bounded regular files')
  fd=os.open(name,file_flags,dir_fd=parent)
  try:
   before=os.fstat(fd)
   if source_stamp(before)!=source_stamp(original):raise ValueError('compiler source changed during open')
   hasher=hashlib.sha256();remaining=before.st_size;chunks=[] if captured is not None else None
   while remaining:
    chunk=os.read(fd,min(65536,remaining))
    if not chunk:raise ValueError('compiler source changed during bounded read')
    hasher.update(chunk);remaining-=len(chunk)
    if chunks is not None:chunks.append(chunk)
   # One sentinel byte detects growth without materializing an unbounded file.
   if os.read(fd,1) or source_stamp(os.fstat(fd))!=source_stamp(before) or source_stamp(os.stat(name,dir_fd=parent,follow_symlinks=False))!=source_stamp(before):raise ValueError('compiler source changed during bounded read')
   total+=before.st_size;result.append({'path':label,'sha256':hasher.hexdigest()})
   if captured is not None:captured[label]=b''.join(chunks)
  finally:os.close(fd)
 def walk(parent,name,label,depth=0):
  nonlocal entries
  if depth>64:raise ValueError('compiler source directory depth budget exceeded')
  original=os.stat(name,dir_fd=parent,follow_symlinks=False)
  if not stat.S_ISDIR(original.st_mode):raise ValueError('compiler source requires regular directories, no symlinks')
  fd=os.open(name,directory_flags,dir_fd=parent)
  try:
   before=os.fstat(fd)
   if source_stamp(before)!=source_stamp(original):raise ValueError('compiler source directory changed during open')
   with os.scandir(fd)as children:
    for child in children:
     entries+=1
     if entries>SOURCE_ENTRY_LIMIT:raise ValueError('compiler source traversal entry budget exceeded')
     info=child.stat(follow_symlinks=False);path=label+'/'+child.name
     if stat.S_ISLNK(info.st_mode):raise ValueError('compiler source symlink forbidden')
     if stat.S_ISDIR(info.st_mode):walk(fd,child.name,path,depth+1)
     elif child.name.endswith('.rs') or label.startswith('khan/runtime') and child.name.endswith('.bin'):add(fd,child.name,path)
   if source_stamp(os.fstat(fd))!=source_stamp(before) or source_stamp(os.stat(name,dir_fd=parent,follow_symlinks=False))!=source_stamp(before):raise ValueError('compiler source directory changed during scan')
  finally:os.close(fd)
 root_before=CORE.lstat()
 anchor=os.open(CORE,directory_flags)
 try:
  if source_stamp(os.fstat(anchor))!=source_stamp(root_before):raise ValueError('compiler source root changed during open')
  walk(anchor,'src','khan/src');walk(anchor,'runtime','khan/runtime')
  for name in ['Cargo.toml','Cargo.lock','rust-toolchain.toml']:add(anchor,name,'khan/'+name)
  # Declared compiler dependency pins are text sources, not run reports.
  _capture_dependency_pins(anchor,add,directory_flags)
  if source_stamp(os.fstat(anchor))!=source_stamp(root_before) or source_stamp(CORE.lstat())!=source_stamp(root_before):raise ValueError('compiler source root changed during scan')
 finally:os.close(anchor)
 result.sort(key=lambda row:row['path'])
 if local_source_v2:inventory_bytes(result,local_source_v2=True)
 return result
def git_identity():
 probe=subprocess.run(['git','-C',str(CORE),'rev-parse','--show-toplevel'],capture_output=True,text=True,timeout=10)
 if probe.returncode:return None
 root=Path(probe.stdout.strip()).resolve()
 if not CORE.is_relative_to(root):raise ValueError('Git root does not contain compiler sources')
 head=subprocess.run(['git','-C',str(root),'rev-parse','HEAD'],capture_output=True,text=True,timeout=10)
 status=subprocess.run(['git','-C',str(root),'status','--porcelain'],capture_output=True,text=True,timeout=10)
 if head.returncode or status.returncode or not re.fullmatch(r'[a-f0-9]{40}|[a-f0-9]{64}',head.stdout.strip()):raise ValueError('actual Git identity unavailable')
 return {'root':str(root),'commit':head.stdout.strip(),'dirty':bool(status.stdout.strip())}
def export(output,*,local_source_v2=False):
 identity=git_identity()
 if not local_source_v2 and identity is None:raise ValueError('docs schema1 requires actual Git identity; use explicit --local-source-v2 for a source-only local bundle')
 output=Path(output).absolute()
 if output.exists():raise FileExistsError(output)
 frozen_sources={}
 inputs=sources(local_source_v2=local_source_v2,captured=frozen_sources);source_digest=digest(inventory_bytes(inputs,local_source_v2=local_source_v2))
 built=run(['cargo','build','--offline','--manifest-path',str(CORE/'Cargo.toml'),'--message-format=json'])
 artifacts=[json.loads(line)for line in built.splitlines()if line.startswith('{')]
 binaries=[Path(row['executable'])for row in artifacts if row.get('reason')=='compiler-artifact' and row.get('target',{}).get('name')=='khan' and row.get('executable')]
 if len(binaries)!=1:raise ValueError('compiler build did not identify exactly one executable')
 compiler=binaries[0];before=compiler.read_bytes()
 baseline=identity['commit']if identity else None
 output.mkdir(parents=True,exist_ok=False)
 results=[];report_examples=[];files={}
 for name,expected,profile in [('square','288\n',None),('loop','42\n',None),('buffers','10\n4\n4\n',None),('records','2\n','data-types-experiment-0'),('constructors','42\ntrue\n','data-types-experiment-0'),('owning-records','7\n99\n','data-types-experiment-0'),('text-bytes','9\n4\n128512\n😀\nİ\n','text-bytes-experiment-0')]:
  original=CORE/'examples'/f'{name}.kh';relative=f'examples/{name}.kh'
  frozen=original.read_bytes(); snapshot=output/relative; snapshot.parent.mkdir(parents=True,exist_ok=True);snapshot.write_bytes(frozen)
  options=['--language-profile',profile] if profile else []
  actual=run([str(compiler),'run',str(snapshot),*options])
  if actual!=expected:raise ValueError(f'example {name} failed: expected {expected!r}, got {actual!r}')
  if original.read_bytes()!=frozen or snapshot.read_bytes()!=frozen:raise RuntimeError(f'example source changed during execution: {name}')
  files[relative]=frozen;results.append({'id':name,'source_path':relative,'source_sha256':digest(files[relative]),'command':['khan','run',relative,*options],'stdout':actual,'expected_stdout':expected,'exit_code':0})
  report_examples.append({'id':name,'source_path':relative,'status':'passed'})
 if compiler.read_bytes()!=before or sources(local_source_v2=local_source_v2)!=inputs:raise RuntimeError('compiler inputs changed while examples executed')
 unexecuted_examples=[]
 for example in sorted((CORE/'examples').glob('*.kh')):
  relative=f'examples/{example.name}'
  if relative in files:continue
  data=example.read_bytes();files[relative]=data
  unexecuted_examples.append({'source_path':relative,'source_sha256':digest(data),'status':'not_run_by_docs_export'})
 for document in sorted((CORE/'docs/spec').glob('*.md')):
  def test_source(match):
   name=match.group(1);original=CORE/'tests'/name;raw=original.read_bytes();relative='test-sources/'+name.removesuffix('.rs')+'.md'
   # Indent inside the fence so source containing fence-looking lines cannot
   # terminate its display. This is source provenance, not an executed report.
   text='# Test source: '+name+'\n\nThis is a source snapshot, not an executed test report. Original source SHA-256: '+digest(raw)+'\n\n```rust\n'+''.join('  '+line+'\n' for line in raw.decode('utf8').splitlines())+'```\n'
   files[relative]=text.encode();return relative
  text=document.read_text().replace('../../examples/', 'examples/').replace('../../web/', 'web/')
  files[document.name]=re.sub(r'\.\./\.\./tests/([A-Za-z0-9_-]+\.rs)',test_source,text).encode()
 for document in sorted((CORE/'web').glob('README*.md')):
  files['web/'+document.name]=document.read_text().replace('../docs/spec/', '../').encode()
 files,source_graph=capture_doc_sources(files,inputs,lambda path,sha:frozen_sources[path])
 source_digest=digest(inventory_bytes(inputs,local_source_v2=local_source_v2))
 evidence={'kind':'khan-local-example-evidence','workspace_baseline_commit':baseline,'workspace_dirty':identity['dirty'] if identity else None,'git_repository_root':identity['root'] if identity else None,'identity_kind':'local-source' if local_source_v2 else 'git-commit','compiler_source_sha256':source_digest,'compiler_sources':inputs,'compiler_binary_sha256':digest(before),'rustc_version':run(['rustc','--version']).strip(),'examples':results,'unexecuted_example_sources':unexecuted_examples,'documentation_source_graph':source_graph,'release_qualified':False,'deployment_authorized':False}
 files['run-evidence.json']=(json.dumps(evidence,indent=2)+'\n').encode()
 files['index.md']=b'''# Khan local language implementation

Khan is being implemented privately. These documents describe the executable scalar, synchronous buffer and opt-in nominal record/ownership experiments; there is no qualified language release or GPU support claim.

- [Implemented grammar](grammar.md)
- [Scalar semantics](scalar-semantics.md)
- [Resource semantics](resources.md)
- [Nominal records](data-types.md)
- [Whole owning records and scoped borrows](owning-records.md)
- [Owned Text and Bytes reference profile](text-bytes.md)
- [Experimental row inference](inference.md)
- [Experimental execution effects](effects.md)
- [Explicit trap and terminal paths](bottom.md)
- [Typed KIR and verification](kir.md)
- [MLIR boundary and limitations](mlir.md)
- [Local developer tools](tooling.md)
- [Build and example provenance](provenance.md)

Examples were run through the production local reference runner. The native backend is an explicit LLVM experiment; MLIR rendering/tool driving exists, but actual toolchain execution remains unverified.
'''
 files['provenance.md']=(f'''# Local compiler provenance

{('The manifest compiler_commit identifies the actual Git baseline '+baseline+', not a claim that dirty sources are committed.') if not local_source_v2 else 'This source-only local bundle has no compiler_commit or Git-history claim; source_identity identifies the exact compiler input inventory.'} Exact local source and binary digests and actual commands/results are retained in the hashed run-evidence.json input.

- Local compiler source fingerprint: {source_digest}
- Local compiler binary SHA-256: {digest(before)}
- Uncommitted workspace: {str(evidence['workspace_dirty']).lower()}
- Release qualified: false
- Deployment authorized: false

Frozen compiler dependency pages reproduce only authenticated UTF-8 bytes from this exact input inventory. Their SHA-256 and original paths identify source provenance, not executed test reports. References outside that inventory are not captured; the website marks references absent from the supplied curation as unavailable.

{len(results)} actual production examples returned their asserted output. This establishes example execution only, not language soundness, GPU execution, release qualification or public provenance.
''').encode()
 for path,data in files.items():
  dest=output/path;dest.parent.mkdir(parents=True,exist_ok=True);dest.write_bytes(data)
 source_identity={'kind':'local-source','source_sha256':source_digest}
 report={'schema_version':1,'kind':'khan-example-report','compiler_commit':baseline,'status':'passed','examples':report_examples}
 if local_source_v2:
  report={'schema_version':2,'kind':'khan-local-example-report','source_identity':source_identity,'status':'passed','examples':report_examples}
 report_bytes=(json.dumps(report,indent=2)+'\n').encode();(output/'examples.json').write_bytes(report_bytes)
 manifest={'schema_version':1,'kind':'khan-docs-bundle','release_id':f'local-language-{source_digest[:12]}','compiler_commit':baseline,'language_version':'scalar-resources-owning-records-text-reference-experiment-0','files':[{'path':p,'sha256':digest(data)} for p,data in sorted(files.items())],'example_test_report':{'path':'examples.json','sha256':digest(report_bytes)}}
 if local_source_v2:
  manifest['schema_version']=2;manifest['kind']='khan-local-docs-bundle';manifest.pop('compiler_commit');manifest['source_identity']=source_identity
 # Documentation capture and rustc metadata collection must not race the
 # compiler inputs whose frozen bytes and inventory are claimed above.
 if compiler.read_bytes()!=before or sources(local_source_v2=local_source_v2)!=inputs:raise RuntimeError('compiler inputs changed while documentation exported')
 (output/'manifest.json').write_text(json.dumps(manifest,indent=2)+'\n');return manifest
if __name__=='__main__':
 parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('output');parser.add_argument('--local-source-v2',action='store_true');args=parser.parse_args()
 try:
  manifest=export(Path(args.output),local_source_v2=args.local_source_v2);print(json.dumps({'docs_manifest_sha256':digest((Path(args.output)/'manifest.json').read_bytes()),'examples':len(json.loads((Path(args.output)/'examples.json').read_text())['examples']),'deployment_authorized':False}))
 except (OSError,RuntimeError,ValueError,subprocess.TimeoutExpired) as error:print(str(error),file=sys.stderr);sys.exit(1)
