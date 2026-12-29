// Neuen Server anlegen: Spiel oder Modpack wählen, dann einrichten
import{tr}from'./i18n.js';
import{h,say,option,api,work,field,check,form,panel,cover,beta,go,ramHint,serverPath,upload,toast}from'./ui.js';
import{games,alias,LOADER,MC,NATIVE}from'./games.js';
import{packSearch,ownPack}from'./mods.js';

const plain=x=>x.toLowerCase().normalize('NFD').replace(/[^a-z0-9 ]/g,'');
export function addPage(){const root=h('div');choose(root,false);return{e:root}}

function choose(root,packs){let sources;const q=h('input',{type:'search',placeholder:packs?'Modpack suchen, z. B. Cobblemon':'Spiel suchen, z. B. Rust oder CS2'});q.ariaLabel=tr(packs?'Modpack suchen':'Spiel suchen');
const tabs=h('nav',{class:'tabs','aria-label':'Spiele oder Modpacks'},['Spiele','Minecraft-Modpacks'].map((t,i)=>h('button',{'aria-current':packs==!!i?'true':null,onclick:()=>choose(root,!!i)},t))),body=h('div');
if(packs){const pick=m=>setup(root,Object.keys(LOADER).find(k=>LOADER[k]==m.loaders[0])||'fabric',m),r=packSearch({q,pick,label:'Server damit erstellen'});sources=r.sources;r.find();body.append(r.e,Object.assign(panel('Eigenes Modpack',ownPack(pick)),{style:'margin-top:24px'}))}
else{const note=h('p',{class:'note muted',role:'status'}),tiles=Object.keys(games).map(k=>({k,n:plain(games[k].n),e:h('button',{class:'game',onclick:()=>setup(root,k)},cover(k),h('span',{},games[k].n,beta(k)))}));
q.oninput=()=>{const w=plain(q.value).split(' ').filter(Boolean);let c=0;for(const t of tiles){const text=`${t.n} ${t.n.replace(/ /g,'')} ${t.k} ${alias[t.k]||''}`,hit=w.every(x=>text.includes(x));t.e.hidden=!hit&&t.k!='steam';if(hit&&t.k!='steam')c++}
say(note,c?c==1?'1 Spiel':`${c} Spiele`:'Nichts gefunden. Über „Anderes Steam-Spiel“ geht es mit einer eigenen App-ID.')};q.oninput();body.append(note,h('div',{class:'catalog'},tiles.map(t=>t.e)))}
root.replaceChildren(h('div',{class:'head'},h('h1',{},'Neuer Server')),tabs,...sources?[sources]:[],h('div',{class:'finder'},q),body);q.focus({preventScroll:true})}

function setup(root,k,pack){const g=games[k],steam=g.t=='steam',own=g.t=='manual',native=NATIVE.includes(g.t),pumpkin=k=='pumpkin',other=k=='steam';
const f={name:h('input',{required:true,maxLength:32,pattern:'[A-Za-z0-9_\\-]+',title:'Buchstaben, Ziffern, _ und -',value:pack?pack.slug.replace(/[^A-Za-z0-9_-]/g,'').slice(0,32):''}),port:h('input',{value:g.port||'',inputMode:'numeric'}),ram:h('input',{type:'number',min:1,required:!steam&&!native}),cores:h('input',{type:'number',min:1}),disk:h('input',{type:'number',min:1}),
version:h('select',{},option('Lädt …','')),java:h('select',{},new Option('Java 21','21'),new Option('Java 25','25')),appid:h('input',{value:g.appid||'',inputMode:'numeric'}),cmd:h('input',{value:g.cmd||'',placeholder:own?'leer: server.jar':'Port als {PORT}'}),ports:h('input',{placeholder:'automatisch'}),file:h('input',{type:'file',accept:'.jar,.zip'})};
const account=check('Mit meinem Steam-Konto laden',{checked:!!g.login}),eula=check(h('span',{},'Ich akzeptiere die ',h('a',{href:'https://aka.ms/MinecraftEULA',target:'_blank',rel:'noopener'},'Minecraft-EULA')),{required:!pumpkin});
if((native||MC.includes(g.t))&&!pack)api('/api/versions/'+g.t).then(l=>f.version.replaceChildren(...l.map(v=>new Option(v))));
const pic=h('div',{},(!pack||pack.loaders.length==1)&&cover(k));
if(pack&&pack.loaders.length!=1)api('/api/modpacks/loader?id='+encodeURIComponent(pack.id),null,{quiet:true}).then(j=>pic.replaceChildren(cover(j.loader)),()=>pic.replaceChildren(cover(k)));
const hints=[pumpkin&&'Experimentell: Pumpkin ist ein freier Nachbau des Minecraft-Servers in Rust und noch nicht fertig. Für eine Welt, die dir wichtig ist, nimm lieber Paper.',k=='bedrock'&&'Für Minecraft auf Handy, Konsole und Windows (Bedrock Edition). Wer die Java Edition spielt, kommt auf diesen Server nicht.',pack&&tr(pack.game?`Das Modpack nutzt ${pack.loaders[0]} für Minecraft ${pack.game}.`:'Die Minecraft-Version gibt das Modpack vor.')+' '+tr('Große Modpacks brauchen oft 6 bis 10 GB RAM. Mitspieler brauchen meist dasselbe Modpack.'),g.login&&'Dieses Spiel braucht ein Steam-Konto, das es besitzt. Melde dich vorher in den Einstellungen unter „Steam-Konto“ an.',steam&&g.cmd&&!g.cmd.includes('{PORT}')&&'Den Port legst du bei diesem Spiel in seiner eigenen Config-Datei fest.',g.cmd?.includes('BitteAendern')&&'Im Startbefehl steht das Passwort „BitteAendern“. Bitte ersetzen.'].filter(Boolean);
const b=h('button',{class:'primary'},'Server erstellen');
const send=()=>work(b,'Wird erstellt …',async()=>{const v={game:k,type:g.t,mod:g.mod,beta:g.beta,pack:pack?.id,eula:eula.input.checked,account:account.input.checked};for(const x of['name','port','ram','cores','disk','version','java','appid','cmd','ports'])v[x]=f[x].value;if(steam)v.mem=v.ram;if(!v.ports)delete v.ports;
await api('/api/servers',v);if(own&&f.file.files[0]){try{await api(`/api/servers/${encodeURIComponent(v.name)}/import`,upload(f.file.files[0]));toast('Dateien importiert.')}catch{}}go(serverPath(v.name))});
const adv=[field('Weitere Ports',f.ports,'Leer: die Ports, die das Spiel braucht. Eigene z. B. als 27016, +1 ist der Port nach dem Hauptport.'),field('Server-App-ID',f.appid),Object.assign(field('Startbefehl',f.cmd,'{PORT} wird durch den Port ersetzt.'),{className:'field wide'})];
root.replaceChildren(h('div',{class:'head'},h('h1',{},pack?pack.title:g.n),h('button',{onclick:()=>choose(root,!!pack)},pack?'Anderes Modpack':'Anderes Spiel')),
h('div',{class:'new'},form({class:'panel stack'},send,h('div',{class:'fields'},field('Servername',f.name,'Ohne Leerzeichen'),!steam&&!own&&!pack&&field(pumpkin?'Version':'Minecraft-Version',f.version),field('Port',f.port),field('RAM in GB',f.ram,ramHint(k,steam||native)),field('CPU-Kerne',f.cores,'Leer: alle'),field('Speicherplatz in GB',f.disk,'Leer: keine Grenze. Ist er voll, hält das Panel den Server an.'),own&&field('Java',f.java),own&&field('Startbefehl',f.cmd),own&&field('Serverdateien (JAR oder ZIP)',f.file)),
steam&&(other||g.cmd?.includes('BitteAendern')?h('div',{class:'fields'},adv):h('details',{class:'wide'},h('summary',{},'Startbefehl und weitere Ports'),h('div',{class:'fields',style:'margin-top:14px'},adv))),steam?account:!pumpkin&&eula,b),
h('aside',{class:'stack'},pic,hints.map(t=>h('p',{class:'muted'},t)))));f.name.focus()}
