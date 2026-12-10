/** Closed schema5 metadata: reject ambiguous keys before decoding the object. */
export function parseOctetJson(text){
 if(typeof text!=='string'||text.length>1048576)throw Error('embedded JSON budget exhausted');
 let at=0,nodes=0;
 const number=/-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/y;
 function fail(message='invalid embedded JSON'){throw Error(message);}
 function space(){while(at<text.length&&/[\t\n\r ]/.test(text[at]))at++;}
 function string(){
  if(text[at]!=='"')fail();const start=at++;
  while(at<text.length){const c=text[at++];if(c==='"')return JSON.parse(text.slice(start,at));if(c==='\\'){if(at>=text.length)fail();at++;}}
  fail();
 }
 function value(depth){
  if(depth>32||++nodes>262144)fail('embedded JSON depth/node budget exhausted');space();
  if(text[at]==='{'){
   at++;space();const keys=new Set();if(text[at]==='}'){at++;return;}
   for(;;){space();const key=string();if(keys.has(key))fail('duplicate embedded JSON key');keys.add(key);space();if(text[at++]!==':')fail();value(depth+1);space();const end=text[at++];if(end==='}')return;if(end!==',')fail();}
  }
  if(text[at]==='['){at++;space();if(text[at]===']'){at++;return;}for(;;){value(depth+1);space();const end=text[at++];if(end===']')return;if(end!==',')fail();}}
  if(text[at]==='"'){string();return;}
  for(const word of ['true','false','null'])if(text.startsWith(word,at)){at+=word.length;return;}
  number.lastIndex=at;const token=number.exec(text);if(!token)fail();at=number.lastIndex;
 }
 value(0);space();if(at!==text.length)fail();return JSON.parse(text);
}
