import hashlib,importlib.util,json,os,tempfile,unittest
from pathlib import Path
from unittest.mock import patch
HERE=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('canonical_exporter',HERE/'export_docs.py');m=importlib.util.module_from_spec(spec);spec.loader.exec_module(m)
def core(root):
 for name in ['src','runtime']:(root/name).mkdir()
 for name in ['Cargo.toml','Cargo.lock','rust-toolchain.toml']:(root/name).write_bytes(b'fixed')
class CanonicalInventory(unittest.TestCase):
 def test_unicode_utf8_digest_and_codepoint_order(self):
  rows=[{'path':'khan/src/'+n+'.rs','sha256':'a'*64}for n in ['é','\ue000','\U00010000','😀']]
  wanted=b'['+b','.join((b'{"path":'+json.dumps(r['path'],ensure_ascii=False).encode('utf8')+b',"sha256":"'+b'a'*64+b'"}')for r in rows)+b']'
  self.assertEqual(m.inventory_bytes(rows,local_source_v2=True),wanted)
  self.assertEqual(m.inventory_bytes(rows),json.dumps(rows,sort_keys=True,separators=(',',':')).encode())
  self.assertNotEqual(hashlib.sha256(wanted).hexdigest(),hashlib.sha256(m.inventory_bytes(rows)).hexdigest())
 def test_path_scalar_and_utf8_byte_limits(self):
  for name in ['khan/src/\ud800.rs','khan/src/\udfff.rs','khan/src/a%2f.rs','khan/src/../a.rs','khan/src/'+('é'*120)+'.rs']:
   with self.subTest(name=repr(name)):self.assertRaises(ValueError,m.inventory_bytes,[{'path':name,'sha256':'a'*64}],local_source_v2=True)
 def test_directory_and_file_symlinks_rejected(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root);outside=root/'foreign';outside.mkdir();(outside/'f.rs').write_text('outside');(root/'src').rmdir();(root/'src').symlink_to(outside)
   with patch.object(m,'CORE',root):self.assertRaises((OSError,ValueError),m.sources)
   (root/'src').unlink();(root/'src').mkdir();(root/'src/link').symlink_to(outside)
   with patch.object(m,'CORE',root):self.assertRaises((OSError,ValueError),m.sources)
   (root/'src/link').unlink();(root/'src/f.rs').symlink_to(outside/'f.rs')
   with patch.object(m,'CORE',root):self.assertRaises((OSError,ValueError),m.sources)
 def test_growth_read_is_bounded_before_materialization(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root);p=root/'src/growth.rs';p.write_bytes(b'abcd');inode=p.stat().st_ino;read=os.read;seen=[];grown=False
   def grow(fd,n):
    nonlocal grown
    if os.fstat(fd).st_ino==inode:
     if not grown:p.write_bytes(b'x'*4194305);grown=True
     data=read(fd,n);seen.append((n,len(data)));return data
    return read(fd,n)
   with patch.object(m,'CORE',root),patch.object(m.os,'read',side_effect=grow):self.assertRaisesRegex(ValueError,'changed|bounded',m.sources)
   self.assertLessEqual(sum(n for _,n in seen),5);self.assertTrue(grown)
 def test_replaced_file_rejects_without_following_link(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root);p=root/'src/r.rs';p.write_bytes(b'abcd');read=os.read;inode=p.stat().st_ino;swapped=False
   def swap(fd,n):
    nonlocal swapped
    if not swapped and os.fstat(fd).st_ino==inode:p.unlink();p.symlink_to(root/'Cargo.toml');swapped=True
    return read(fd,n)
   with patch.object(m,'CORE',root),patch.object(m.os,'read',side_effect=swap):self.assertRaisesRegex(ValueError,'changed|regular',m.sources)
 def test_incremental_count_limit_precedes_extra_file_hash(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root)
   for i in range(4094):(root/'src'/f'{i}.rs').write_bytes(b'')
   with patch.object(m,'CORE',root):self.assertRaisesRegex(ValueError,'count budget',m.sources)
 def test_real_unicode_paths_inventory_is_sorted_and_old_encoding_stable(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root)
   for n in ['é','\ue000','\U00010000','😀']:(root/'src'/f'{n}.rs').write_bytes(b'// exact Unicode file\n')
   with patch.object(m,'CORE',root):rows=m.sources(local_source_v2=True)
   self.assertEqual(rows,sorted(rows,key=lambda r:r['path']))
   self.assertEqual(m.inventory_bytes(rows),json.dumps(rows,sort_keys=True,separators=(',',':')).encode())
 def test_initial_size_budget_precedes_allocation(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root);p=root/'src/large.rs'
   with p.open('wb')as f:f.truncate(4194305)
   with patch.object(m,'CORE',root),patch.object(m.os,'read',side_effect=AssertionError('oversize file read')):self.assertRaisesRegex(ValueError,'bounded',m.sources)
 def test_non_source_entries_still_have_a_traversal_limit(self):
  with tempfile.TemporaryDirectory()as d:
   root=Path(d);core(root)
   for i in range(16385):(root/'src'/str(i)).touch()
   with patch.object(m,'CORE',root):self.assertRaisesRegex(ValueError,'entry budget',m.sources)
 def test_canonical_bytes_count_and_size_are_precharged(self):
  rows=[{'path':'khan/src/'+str(i).zfill(4),'sha256':'a'*64}for i in range(4097)]
  self.assertRaisesRegex(ValueError,'count budget',m.inventory_bytes,rows,local_source_v2=True)
  rows=[{'path':'khan/src/'+'a'*220+str(i).zfill(4),'sha256':'a'*64}for i in range(4096)]
  self.assertRaisesRegex(ValueError,'JSON byte budget',m.inventory_bytes,rows,local_source_v2=True)
if __name__=='__main__':unittest.main()
