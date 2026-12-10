import {readFile} from 'node:fs/promises';
import {instantiatePackage} from './wasm-runtime.mjs';
const [manifestPath,modulePath,entry='main']=process.argv.slice(2);
if(!manifestPath||!modulePath)throw new Error('usage: node returned-consumer.mjs MANIFEST MODULE [SCALAR_ENTRY]');
const manifest=JSON.parse(await readFile(manifestPath,'utf8'));
if(manifest.schema_version!==7||manifest.abi_version!=='returned-loans-wasm-v2')throw new Error('consumer requires returned-loans-wasm-v2 envelope7');
const instance=await instantiatePackage(manifest,new Uint8Array(await readFile(modulePath)),{output:text=>process.stdout.write(text)});
try{
 instance.call(entry);
 const snapshot=instance.snapshot();
 if(snapshot.resource_bytes!==0||snapshot.resource_handles!==0||snapshot.resource_roots!==0||snapshot.resource_views!==0)throw new Error('scalar entry leaked returned controls or owners');
}finally{instance.dispose();}
