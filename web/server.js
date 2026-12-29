// Seite eines Servers
import{tr,lang}from'./i18n.js';
import{h,raw,plain,say,option,versionText,api,ask,prompt_,playersText,toast,work,field,secret,ramHint,check,panel,form,filePick,upload,icon,gb,session,isAdmin,gameOf,cover,lamp,usage,controls,go,serverPath,LOADER,isJava,beta}from'./ui.js';
import{MC,NATIVE,games}from'./games.js';
import{results,ownPack}from'./mods.js';
import{addons}from'./addons.js';

const RIGHTS=[
['Bedienen',[['start','Starten'],['stop','Stoppen'],['restart','Neu starten'],['kill','Sofort beenden','Ungespeicherte Spielstände gehen dabei verloren.']]],
['Konsole',[['console','Konsole ansehen'],['command','Befehle eingeben','Damit lassen sich auch Spieler bannen oder zu Operatoren machen.']]],
['Spiel verwalten',[['config','Config ändern'],['players','Whitelist und Blacklist'],['mods','Mods und Plugins installieren','Mods führen eigenen Code auf dem Server aus.']]],
['Dateien und Backups',[['backup','Backups erstellen und herunterladen'],['restore','Backups zurückspielen und löschen'],['files','Dateien ändern','Gibt fast volle Kontrolle über diesen Server.']]]];
const NAMES=Object.fromEntries(RIGHTS.flatMap(g=>g[1].map(r=>[r[0],r[1]])));
const NEEDS={command:'console',restore:'backup'};
const PRESETS=[['Nur starten',['start']],['Bedienen',['start','stop','restart','console']],['Alles',Object.keys(NAMES)]];

/// Was ein Recht auf diesem Server zusätzlich bedeutet
function extraHint(k,s,game){const steam=s.type=='steam';
if(k=='config')return!steam?'Auch „Spielerkonten prüfen“: Ist das aus, kann sich jeder unter dem Namen eines Operators anmelden.':'Auch Passwörter, bei vielen Spielen das für Admins im Spiel.';
if(k=='players'&&game.lists?.some(l=>l.key=='admins'))return'Bei diesem Spiel gehört die Admin-Liste dazu: Wer darauf steht, ist im Spiel Admin.';
if(k=='mods'&&steam)return'Gilt auch für die Felder unter „Config“, die Mods oder fremde Karten laden.';
if(k=='command'&&steam)return'Bei manchen Spielen laden Befehle auch Mods oder Karten aus dem Workshop.'}

/// Reiter dieses Servers für den angemeldeten Benutzer
function tabsOf(s,g){const r=x=>s.rights.includes(x),mc=isJava(s);
return[['konsole','Konsole',r('console')],['config','Config',(mc||g.has_config)&&r('config')],['spieler','Spieler',(mc||g.lists?.length>0)&&r('players')],['mods',LOADER[s.type]||g.mods?'Mods':'Plugins',r('mods')&&(s.type=='paper'||!!LOADER[s.type]||!!g.mods)],['backups','Backups',r('backup')],['dateien','Dateien',r('files')],['einstellungen','Einstellungen',isAdmin()]].filter(t=>t[2])}

export function serverPage(s,wanted,game={}){const name=s.name,url=a=>`/api/servers/${encodeURIComponent(name)}/${a}`,tabs=tabsOf(s,game),tab=(tabs.find(t=>t[0]==wanted)||tabs[0]||[])[0];
const light=lamp(),use=usage(),ver=h('span'),who=h('span'),hero=h('div',{class:'hero'}),alert=h('p',{class:'alert',role:'status'}),body=h('div');
let view={};const tick=async()=>{const j=await api(url('log'),null,{quiet:true});paint(j);view.tick?.(j);return j};
const ctl=controls(name,tick),kill=h('button',{class:'quiet danger',onclick:async()=>{if(loading?await ask('Laden abbrechen?','Was schon da ist, bleibt. Später geht es unter „Einstellungen“ weiter.','Laden abbrechen'):await ask('Server sofort beenden?','Nicht gespeicherte Spielstände gehen verloren. Normalerweise reicht „Stoppen“.','Sofort beenden',true)){await api(url('kill'),{});tick()}}});let loading;
ctl.e.append(kill);
function paint(j){loading=j.state=='installing';say(kill,loading?'Laden abbrechen':'Sofort beenden');light.set(j.state);use.set(j);ver.textContent=versionText(j.ver);who.textContent=playersText(j.players)+(j.players?.map?', '+tr(`Karte ${j.players.map}`):'');who.hidden=!j.players;who.title=j.players?.names?.join(', ')||'';hero.classList.toggle('off',j.state=='stopped');const note=j.state=='stopped'&&j.problem||j.warning;say(alert,note||'');alert.hidden=!note;ctl.set(j.state,j.rights||s.rights);kill.hidden=!(j.rights||s.rights).includes('kill')||j.state=='stopped'}
hero.append(cover(gameOf(s)),h('div',{},h('div',{class:'top'},h('div',{},h('h1',{},raw(name),beta(gameOf(s))),h('div',{class:'meta'},light.e,who,ver,s.port?h('span',{},`Port ${s.port}`):null)),ctl.e),use.e));
const views={konsole,config,spieler,mods,backups,dateien,einstellungen};
if(tab)view=views[tab]({s,url,body,tick,game})||{};else body.append(h('p',{class:'empty'},'Mehr hat ein Admin für dich auf diesem Server nicht freigegeben.'));
paint(s);
return{e:h('div',{},hero,alert,tabs.length>1&&h('nav',{class:'tabs','aria-label':'Bereiche'},tabs.map(t=>h('a',{href:'#'+serverPath(name,t[0]),'aria-current':t[0]==tab?'page':null},t[1]))),body),tick}}

function konsole({s,url,body,tick,game}){const log=h('pre',{class:'console',tabIndex:0,'aria-label':'Konsole'}),line=h('input',{placeholder:'Befehl eingeben','aria-label':'Konsolenbefehl',autocomplete:'off',spellcheck:false});let first=true;
if(game.notes?.length)body.append(h('div',{class:'hint'},game.notes.map(t=>h('p',{},t))));
body.append(log);if(s.rights.includes('command'))body.append(form({class:'prompt'},async()=>{const cmd=line.value;if(!cmd)return;line.value='';try{await api(url('cmd'),{cmd});tick()}catch(e){line.value=cmd;throw e}},line));
const quick=game.commands?.length&&s.rights.includes('command')&&h('div',{class:'actions quick'},game.commands.map(c=>h('button',{onclick:async e=>{let cmd=c.cmd;if(cmd.includes('{text}')){const t=await prompt_(c.label);if(!t)return;cmd=cmd.replaceAll('{text}',t)}await api(url('cmd'),{cmd});toast(`„${c.label}“ gesendet.`);tick()}},c.label)));if(quick)body.append(quick);
return{tick(j){if(quick)quick.hidden=j.state!='running';const end=first||log.scrollTop+log.clientHeight>=log.scrollHeight-20,t=plain(j.log)?.replace(/^\[Panel\] .*/gm,x=>tr(x))||tr('Noch keine Ausgabe. Sie erscheint hier, sobald der Server startet.');if(log.textContent!=t)log.textContent=t;if(end)log.scrollTop=log.scrollHeight;first=false}}}

function config({s,url,body,game}){const box=h('div'),msg=h('span',{class:'muted',role:'status'}),b=h('button',{class:'primary'},'Config speichern'),find=h('input',{type:'search',placeholder:'Einstellung suchen','aria-label':'Einstellung suchen'});let rows=[],dirty=new Set();const mods=s.rights.includes('mods');
const value=i=>i.type=='checkbox'?String(i.checked):i.value;
const f=form({class:'panel'},()=>work(b,'Speichert …',async()=>{const v={};for(const r of rows)if(dirty.has(r.key))v[r.key]=value(r.input);if(!dirty.size)return toast('Es gibt nichts zu speichern.');
const r=await api(url('config'),v);toast(r.restart?'Gespeichert. Gilt ab dem nächsten Neustart.':'Gespeichert.');await load()}),find,box,h('div',{class:'save actions'},b,msg));
function control(x){if(x.type=='bool'){const v=x.value??x.default,c=check(x.label,{checked:v=='true'});c.input.indeterminate=v==null;return[c,c.input]}
// Steht der Text schon im Wert (Karte KF-Hell), ist es ein Name aus dem Spiel und bleibt, wie er ist
const opt=o=>Array.isArray(o)?String(o[0]).includes(o[1])?new Option(o[1],o[0]):option(o[1],o[0]):new Option(o);let i;
if(x.type=='select'&&!x.custom){i=h('select',{},x.options.map(opt));if(x.value!=null&&![...i.options].some(o=>o.value==x.value))i.prepend(x.value?new Option(x.value):option('Nicht festgelegt',''));if(x.value==null){const d=x.options.find(o=>o[0]==x.default);i.prepend(option(d?`Standard (${tr(d[1])})`:'Nicht festgelegt',''));x={...x,value:''}}}
else if(x.type=='select'){const id='l-'+x.key;i=h('input',{maxLength:300,list:id,placeholder:x.default||''});const d=h('datalist',{id},x.options.map(o=>h('option',{value:o[0]},o[1])));i.value=x.value??'';return[field(x.label,h('span',{class:'combo'},i,d)),i]}
else if(x.type=='int'||x.type=='float'){const [min,max]=x.options||[];i=h("input",{type:"number",step:x.type=="int"?1:"any",min,max,placeholder:x.default||'',required:isJava(s)})}
else i=h('input',{type:x.type=='password'?'password':'text',autocomplete:'off',maxLength:Array.isArray(x.options)?x.options[1]:300,placeholder:x.type=='password'?'':x.default||''});
i.value=x.value??'';if(x.type!='password')return[field(x.label,i),i];
return[field(x.label,secret(i)),i]}
async function load(){const l=await api(url('config'));dirty=new Set();const groups=new Map();
rows=l.map(x=>{const need=mods?null:x.mods;if(need=='own')x.custom=false;const[e,input]=control(x),hint=[x.value==null&&isJava(s)&&'Noch nicht festgelegt, Minecraft entscheidet beim ersten Start.',x.hint,x.pending&&'Gilt ab dem nächsten Start.',need&&{always:'Gesperrt, weil es Mods oder fremde Inhalte lädt. Dafür brauchst du das Recht „Mods und Plugins installieren“.',own:'Eigene Werte gehen nur mit dem Recht „Mods und Plugins installieren“.',workshop:'Karten aus dem Workshop gehen nur mit dem Recht „Mods und Plugins installieren“.'}[need]].filter(Boolean).map(tr).join(' ');if(hint)(x.type=='bool'?e.lastChild:e).append(h('small',{},hint));input.disabled=need=='always';
const mark=()=>{dirty.add(x.key);say(msg,dirty.size==1?'1 Änderung noch nicht gespeichert':`${dirty.size} Änderungen noch nicht gespeichert`)};input.addEventListener('input',mark);
const g=x.group||'';if(!groups.has(g))groups.set(g,[]);groups.get(g).push(e);return{key:x.key,e,input,text:`${tr(x.label)} ${x.key} ${tr(x.hint||'')}`.toLowerCase()}});
box.replaceChildren(...[...groups].map(([g,l])=>h('section',{class:'group'},g&&h('h2',{},g),h('div',{class:'settings'},l))));find.hidden=l.length<16;filter();
say(msg,l.some(x=>x.pending)?'Einige Änderungen gelten erst ab dem nächsten Start.':'')}
function filter(){const w=find.value.toLowerCase();for(const r of rows)r.e.hidden=!r.text.includes(w);for(const g of box.children)g.hidden=[...g.querySelectorAll('.settings>*')].every(e=>e.hidden)}
find.oninput=filter;find.onkeydown=e=>{if(e.key=='Enter')e.preventDefault()};
if(game.checked=='docs')body.append(h('p',{class:'note muted'},'Diese Einstellungen stammen aus der Dokumentation des Spiels und sind noch nicht an einem laufenden Server geprüft.'));
body.append(f);load()}

/// Admins, Gebannte und Whitelist als einfache Listen
const IDS={steamid64:['SteamID64, z. B. 76561198000000000','7656\\d{13}'],steamid:['SteamID, z. B. STEAM_0:1:12345 oder [U:1:24691]',null],name:['Name',null]};
function listen({url,body}){const box=h('div',{class:'two'});body.append(box);
const send=async b=>{const r=await api(url('lists'),b);if(r.restart)toast('Gespeichert. Manche Spiele lesen die Liste erst beim nächsten Neustart.');await load()};
async function load(){const j=await api(url('lists'));box.replaceChildren(...Object.entries(j).map(([k,l])=>{const[hint,pattern]=IDS[l.id]||IDS.name,i=h('input',{placeholder:hint,title:hint,'aria-label':`${tr(l.label)}: ${tr(hint)}`,required:true,maxLength:64,pattern});
return panel(l.label,h('div',{class:'stack'},form({class:'inline wide'},()=>send({list:k,value:i.value.trim()}),i,h('button',{},'Hinzufügen')),h('div',{class:'wide'},l.entries.length?l.entries.map(x=>h('div',{class:'line'},h('span',{},raw(x)),h('button',{class:'quiet',onclick:e=>work(e.target,'',()=>send({list:k,value:x,remove:true}))},'Entfernen'))):h('p',{class:'muted'},'Noch keine Einträge.'))))}))}
load()}

function spieler(o){if(!isJava(o.s))return listen(o);const{url,body}=o;const on=check('Whitelist aktiv',{onchange:async()=>{try{const r=await api(url('config'),{'white-list':String(on.input.checked)});toast(r.restart?'Gespeichert. Gilt ab dem nächsten Neustart.':'Gespeichert.')}finally{load()}}},'Nur eingetragene Spieler dürfen beitreten.');
const lists={whitelist:h('div'),banned:h('div')},who={whitelist:h('input',{placeholder:'Spielername','aria-label':'Spielername für die Whitelist',maxLength:16,required:true}),banned:h('input',{placeholder:'Spielername','aria-label':'Spielername für die Blacklist',maxLength:16,required:true})},why=h('input',{placeholder:'Grund (optional)','aria-label':'Grund',maxLength:200});
const change=async(list,b)=>{try{await api(url('players'),{list,...b})}finally{await load()}};
async function load(){const j=await api(url('players'));on.input.checked=!!j.enabled;on.input.indeterminate=j.enabled==null;
for(const k in lists)lists[k].replaceChildren(...(j[k].length?j[k].map(p=>h('div',{class:'line'},h('span',{},raw(p.name),p.reason&&h('small',{},raw(p.reason))),h('button',{class:'quiet',onclick:e=>work(e.target,'',()=>change(k,{name:p.name,remove:true}))},k=='banned'?'Entbannen':'Entfernen'))):[h('p',{class:'muted'},k=='banned'?'Niemand ist gebannt.':'Noch niemand eingetragen.')]))}
body.append(h('div',{class:'two'},
panel('Whitelist',h('div',{class:'stack'},on,form({class:'inline wide'},async()=>{await change('whitelist',{name:who.whitelist.value});who.whitelist.value=''},who.whitelist,h('button',{},'Hinzufügen')),Object.assign(lists.whitelist,{className:'wide'}))),
panel('Blacklist',h('div',{class:'stack'},h('p',{class:'lead'},'Gebannte Spieler können nicht mehr beitreten.'),form({class:'inline wide'},async()=>{await change('banned',{name:who.banned.value,reason:why.value});who.banned.value=why.value=''},who.banned,why,h('button',{},'Bannen')),Object.assign(lists.banned,{className:'wide'})))));load()}

function mods({s,url,body,game}){if(game.mods)return addons({s,url,body,game});const loader=LOADER[s.type],box=h('div'),q=h('input',{type:'search'});let packs=false,timer;const both=check('Auch Mods zeigen, die alle Mitspieler selbst installieren müssen'),all=both.input;
const install=async(m,b,note)=>work(b,'Installiert …',()=>api(url('mods'),{id:m.id,title:m.title})).then(j=>{b.disabled=true;say(b,'Installiert, gilt ab Neustart');if(j.missing.length)note(`Braucht zusätzlich ${j.missing.join(', ')}. Das gibt es auf Modrinth nicht passend, bitte von Hand unter „Dateien“ hochladen.`)});
const putPack=async m=>{if(!await ask(`„${m.title}“ installieren?`,'Die bisherigen Mods werden in einen Ordner „vor-modpack-…“ verschoben, die Welt bleibt. Am besten vorher ein Backup machen.','Modpack installieren'))return;await api(url('modpack'),{id:m.id,title:m.title});go(serverPath(s.name,'konsole'))};
function show(){const r=packs?results({kind:'modpack',label:'Modpack installieren',pick:putPack,found:n=>`${n} Modpacks für ${loader} ${s.version}`}):results({kind:loader?'mod':'plugin',label:loader?'Mod installieren':'Plugin installieren',pick:install,found:n=>loader?`${n} Mods für diesen Server`:`${n} Plugins für diesen Server`});
const find=()=>r.load(packs?`/api/modpacks?loader=${s.type}&version=${encodeURIComponent(s.version)}&q=${encodeURIComponent(q.value)}`:url(`mods?q=${encodeURIComponent(q.value)}${all.checked?'&all=1':''}`));
q.value='';q.placeholder=tr(packs?'Modpack auf Modrinth suchen':loader?'Mod auf Modrinth suchen':'Plugin auf Modrinth suchen');q.ariaLabel=q.placeholder;all.onchange=find;q.oninput=()=>{clearTimeout(timer);timer=setTimeout(find,350)};
const miss=s.pack?.missing?.length&&`Diese Mods fehlen noch, bitte von Hand in den Ordner „mods“ laden: ${s.pack.missing.map(x=>x.name).join(', ')}. Die Links stehen in der Konsole.`;
box.replaceChildren(...[loader&&isAdmin()&&h('nav',{class:'tabs','aria-label':'Mods oder Modpacks'},['Mods','Modpacks'].map((t,i)=>h('button',{'aria-current':packs==!!i?'true':null,onclick:()=>{packs=!!i;show()}},t))),
packs&&s.pack&&h('p',{class:'note'},tr(`Installiert: ${(s.pack.title+' '+s.pack.version).trim()}.`)+' ',miss),
h('div',{class:'finder'},q),h('p',{class:'lead'},packs?'Ein Modpack ersetzt die bisherigen Mods, die Welt bleibt. Mitspieler brauchen meist dasselbe Modpack.':loader?'Hier stehen nur Mods, die auf dem Server reichen. Mitspieler müssen dafür nichts installieren.':'Paper lädt Plugins, keine Mods.'),loader&&!packs&&both,r.e,
packs&&Object.assign(panel('Eigenes Modpack',ownPack(putPack)),{style:'margin-top:24px'})].filter(Boolean));find()}
body.append(box);show()}

const when=t=>tr(`${t.slice(8,10)}.${t.slice(5,7)}.${t.slice(0,4)}, ${t.slice(11,16).replace('-',':')} Uhr`),size=x=>x>=1073741824?gb(x)+' GB':new Intl.NumberFormat(lang,{minimumFractionDigits:1,maximumFractionDigits:1}).format(x/1048576)+' MB';
function backups({s,url,body}){let busy=null;const list=h('div'),msg=h('span',{role:'status'}),now=h('button',{class:'primary',onclick:()=>send({do:'run'})},'Backup erstellen'),restore=s.rights.includes('restore');
const send=async b=>{await api(url('backups'),b);await load()};
const path=h('input'),src=h('input'),label=h('span'),next=h('p',{class:'muted'}),auto=check('Automatisch sichern',{},'Ist der Server aus und hat sich nichts geändert, entsteht kein neues Backup.'),n=h('input',{inputMode:'numeric',required:true}),unit=h('select',{'aria-label':'Einheit'},[[60,'Stunden'],[1440,'Tage'],[1,'Minuten']].map(([v,t])=>h('option',{value:v},t))),every=h('div',{class:'inline'},n,unit),keep=h('input',{inputMode:'numeric',placeholder:'unbegrenzt'});let count=0,limit=0,asked=0,shown;
const sync=()=>{n.disabled=unit.disabled=!auto.input.checked};auto.input.onchange=()=>{sync();if(auto.input.checked&&!limit&&!keep.value)keep.value=5};
const plan=async()=>{const k=Number(keep.value.trim()||0),minutes=auto.input.checked?Number(n.value.trim().replace(',','.'))*unit.value:0;if(k&&count>=k&&k!=limit&&!await ask('Alte Backups löschen?',`Beim nächsten Backup werden die ältesten gelöscht, bis noch ${k} da sind. Jetzt sind es ${count}.`,'Speichern',true))return;
await send({do:'plan',every:minutes?String(Math.round(minutes)):auto.input.checked?'?':'0',keep:String(k)});await load(true);toast('Zeitplan gespeichert.')};
async function load(first){asked=Date.now();const j=await api(url('backups'),null,{quiet:!first}),same=JSON.stringify(j);if(!first&&same==shown)return;shown=same;busy=j.busy;now.disabled=busy;msg.className=j.last&&!j.last.ok&&!busy?'error':'muted';say(msg,busy?'Läuft …':j.last?.text||'');
count=j.list.length;limit=j.keep;next.hidden=!j.next;if(j.next)say(next,`Nächstes automatisches Backup: ${when(j.next)}`);
if(first){auto.input.checked=j.every>0;const m=j.every||1440,u=m%1440?m%60?1:60:1440;unit.value=u;n.value=m/u;keep.value=j.keep||'';sync();path.value=j.path;src.value=j.src;src.placeholder=tr(j.minecraft?'automatisch':'z. B. Saves oder ~/.config/Spiel');say(label,j.minecraft?'Was sichern (leer: Welt samt Nether und End)':'Ordner, in dem das Spiel seine Welt speichert')}
list.replaceChildren(...(j.list.length?j.list.map(b=>h('div',{class:'line'},h('span',{},when(b.time),h('small',{},size(b.size)+(b.auto?', '+tr('automatisch vor einer Wiederherstellung'):''))),h('div',{class:'actions'},
restore&&h('button',{disabled:busy,onclick:async()=>{if(await ask(`Welt auf ${when(b.time)} zurücksetzen?`,'Der jetzige Stand wird vorher automatisch gesichert.','Wiederherstellen'))send({do:'restore',file:b.name})}},'Wiederherstellen'),
h('button',{class:'quiet',onclick:async()=>{const at=url('backups/'+encodeURIComponent(b.name));location.href=at+'?link='+(await api(at+'/link')).link}},'Herunterladen'),
restore&&h('button',{class:'quiet danger',disabled:busy,onclick:async()=>{if(await ask('Backup löschen?',`Das Backup vom ${when(b.time)} ist danach endgültig weg.`,'Backup löschen',true))send({do:'delete',file:b.name})}},'Löschen')))):[h('p',{class:'muted'},'Noch keine Backups.')]));if(j.list.length>1)list.append(h('p',{class:'muted'},`Alle Backups zusammen: ${size(j.list.reduce((n,b)=>n+b.size,0))}`))}
body.append(panel('Backups der Welt',h('div',{class:'stack'},h('div',{class:'actions'},now,msg),next,Object.assign(list,{className:'wide'}))));
if(restore)body.append(panel('Zeitplan',form({class:'stack'},plan,auto,h('div',{class:'two wide'},h('div',{class:'field'},'Abstand',every),field('Höchstens behalten',keep,'Ist die Zahl erreicht, löscht jedes neue Backup das älteste, auch von Hand erstellte. Leer: alle bleiben.')),h('button',{},'Zeitplan speichern'))));
if(isAdmin())body.append(panel('Speicherort',form({class:'stack'},async()=>{await send({do:'settings',path:path.value,src:src.value});await load(true);toast('Speicherort gespeichert.')},
h('div',{class:'two wide'},field('Ordner für Backups',path,'Pfad auf dem Rechner mit dem Panel, z. B. ein NAS unter /mnt/backup. Vorhandene Backups werden nicht verschoben.'),field(label,src)),h('button',{},'Speicherort speichern'))));
load(true);// Kleine Backups nach Zeitplan sind fertig, bevor `backup` hier je auffällt
return{tick(j){if(busy!=null&&(j.backup!=busy||Date.now()-asked>10000))load().catch(()=>{})}}}

function dateien({url,body}){let dir='';const crumbs=h('nav',{class:'crumbs','aria-label':'Ordner'}),list=h('div'),bar=h('div',{class:'actions'}),box=panel(null,h('div',{class:'head'},crumbs,bar),list);
const join=(a,b)=>a?a+'/'+b:b;
const drop=(p,folder)=>h('button',{class:'quiet danger',onclick:async()=>{const n=p.split('/').pop();if(await ask(`„${n}“ löschen?`,folder?'Der Ordner und alles darin ist danach endgültig weg.':'Die Datei ist danach endgültig weg.','Löschen',true)){await api(url('remove'),{path:p});toast(`„${n}“ gelöscht.`);browse(dir)}}},'Löschen');
const load=p=>h('button',{class:'quiet',onclick:async()=>{location.href=(await api(url('download?path='+encodeURIComponent(p)))).url}},'Herunterladen');
function trail(p){const parts=p?p.split('/'):[];crumbs.replaceChildren(h('button',{class:'quiet',onclick:()=>browse('')},'Hauptordner'),...parts.flatMap((x,i)=>['/',h('button',{class:'quiet',onclick:()=>browse(parts.slice(0,i+1).join('/'))},raw(x))]))}
async function browse(p){const j=await api(url('files?path='+encodeURIComponent(p)));trail(p);
if(j.dir){dir=p;bar.replaceChildren(filePick('Hochladen','',async f=>{await api(url('upload'),upload(f,{path:dir}));toast(`„${f.name}“ hochgeladen.`);browse(dir)}),filePick('JAR oder ZIP importieren','.jar,.zip',async f=>{await api(url('import'),upload(f));toast('Importiert.');browse(dir)}));
const l=[...j.dir].sort((a,b)=>b.endsWith('/')-a.endsWith('/'));list.replaceChildren(...(l.length?l.map(x=>h('button',{class:'entry',onclick:()=>browse(join(p,x.replace(/\/$/,'')))},icon(x.endsWith('/')?'folder':'file'),raw(x.replace(/\/$/,'')))).map((e,i)=>h('div',{class:'file-row'},e,load(join(p,l[i].replace(/\/$/,''))),drop(join(p,l[i].replace(/\/$/,'')),l[i].endsWith('/')))):[h('p',{class:'muted'},'Dieser Ordner ist leer.')]))}
else{const t=h('textarea',{value:j.text,spellcheck:false,'aria-label':`Inhalt von ${p}`}),b=h('button',{class:'primary',onclick:()=>work(b,'Speichert …',async()=>{await api(url('save'),{path:p,text:t.value});toast('Datei gespeichert.')})},'Datei speichern');bar.replaceChildren(load(p),b);list.replaceChildren(t)}}
body.append(box);browse('')}

function einstellungen({s,url,body,tick,game}){const native=NATIVE.includes(s.type),mc=native||MC.includes(s.type),steam=s.type=='steam';
const port=h('input',{value:s.port||'',inputMode:'numeric'}),ports=h('input',{value:s.ports||'',placeholder:'z. B. +1, 27016'}),ram=h('input',{value:(steam?s.mem:s.ram)||'',inputMode:'decimal'}),cores=h('input',{value:s.cores||'',inputMode:'decimal'}),disk=h('input',{value:s.disk||'',inputMode:'numeric'}),auto=check('Beim Start automatisch updaten',{checked:s.autoupdate!==false},'Ausgeschaltet startet der Server sofort mit der vorhandenen Version.'),start=check('Nach einem Neustart des Rechners automatisch starten',{checked:s.autostart!==false},'Nur, wenn er vorher lief. Einen gestoppten Server lässt das Panel aus.');
body.append(zugriff({s,url,game}),panel('Leistung und Netzwerk',form({class:'stack'},async()=>{await api(url('port'),{port:port.value,ports:ports.value,ram:ram.value,cores:cores.value,disk:disk.value,autoupdate:auto.input.checked,autostart:start.input.checked});toast('Gespeichert. Gilt ab dem nächsten Start.')},
h('div',{class:'fields'},field('Port',port),field('Weitere Ports',ports,s.fixed_ports?.length?s.fixed_ports.length==1?`Port ${s.fixed_ports[0]} braucht das Spiel, den öffnet das Panel immer. Hier nur zusätzliche eintragen.`:`Die Ports ${s.fixed_ports.join(', ')} braucht das Spiel, die öffnet das Panel immer. Hier nur zusätzliche eintragen.`:'Für Serverliste oder Voice-Chat. +1 ist der Port nach dem Hauptport.'),field('RAM in GB',ram,ramHint(gameOf(s),steam||native)),field('CPU-Kerne',cores),field('Speicherplatz in GB',disk,'Leer: keine Grenze. Ist er voll, hält das Panel den Server an. Backups zählen nicht dazu.')),steam&&auto,start,h('button',{class:'primary'},'Einstellungen speichern'))));
const ver=h('select',{'aria-label':s.type=='pumpkin'?'Version':'Minecraft-Version'},option('Lädt …','')),soft=h('div',{class:'stack'});
if(mc){soft.append(form({class:'inline'},async()=>{if(!await ask(`Zu Version ${ver.value} wechseln?`,'Welten lassen sich nicht auf ältere Versionen zurücksetzen. Mach vorher ein Backup.','Version wechseln'))return;await api(url('version'),{version:ver.value});s.version=ver.value;tick()},ver,h('button',{},'Version wechseln')));
api('/api/versions/'+s.type).then(l=>{ver.replaceChildren(...l.map(v=>new Option(v)));ver.value=l.includes(s.version)?s.version:l[0]})}
if(steam){const t=h('p',{class:'lead'}),b=h('button');const show=()=>{const own=s.steam=='own';say(t,own?'Wird mit deinem Steam-Konto geladen. Updates beim Start macht das Panel nur, wenn du selbst startest.':s.steam?'Wird mit dem Steam-Konto eines anderen Profils geladen.':'Wird ohne Steam-Konto geladen.');say(b,own?'Ohne Konto laden':'Mein Steam-Konto verwenden');b.onclick=async()=>{await api(url('steam'),{use:!own});s.steam=own?'':'own';show()}};show();soft.append(t,b)}
soft.append(h('div',{},h('button',{onclick:async()=>{await api(url('install'),{});tick();toast('Serverdateien werden neu geladen.')}},'Serverdateien neu laden'),h('p',{class:'muted',style:'margin-top:6px'},steam?'Holt Updates und repariert beschädigte Dateien. Die Welt bleibt.':'Repariert beschädigte Dateien. Die Welt bleibt.')));
if(!mc){const cmd=h('textarea',{class:'command',rows:4,value:s.cmd||'',spellcheck:false,'aria-label':'Startbefehl'}),own=games[s.game]?.cmd;
body.append(panel('Startbefehl',form({class:'stack'},async()=>{await api(url('command'),{cmd:cmd.value});s.cmd=cmd.value;toast('Startbefehl gespeichert. Gilt ab dem nächsten Start.')},
h('p',{class:'lead'},'{PORT} ersetzt das Panel durch den Port. Viele Werte daraus stehen auch unter „Config“ und lassen sich dort einfacher ändern.'),cmd,
h('div',{class:'actions'},h('button',{class:'primary'},'Startbefehl speichern'),own&&h('button',{type:'button',onclick:()=>{cmd.value=own;toast('Vorlage eingesetzt, noch nicht gespeichert.')}},'Vorlage einsetzen')))))}
body.append(panel('Version und Serverdateien',soft),panel('Server löschen',h('div',{class:'stack',style:'margin-top:4px'},h('p',{class:'lead'},'Löscht den Server samt Welt. Backups bleiben am Speicherort liegen.'),h('button',{class:'danger',onclick:async()=>{if(await ask(`„${s.name}“ löschen?`,'Der Server und seine Welt sind danach endgültig weg.','Server löschen',true)){await api(url('delete'),{});go('/')}}},'Server löschen'))))}

/// Wer darf auf diesen Server, und was genau
function zugriff({s,url,game}){const people=h('div',{class:'wide'}),add=h('div',{class:'wide'}),open=new Set();
const what=r=>r.length?r.length==Object.keys(NAMES).length?'Darf alles auf diesem Server':r.map(k=>tr(NAMES[k])).join(', '):'Darf den Server nur sehen';
function person(u){const text=h('small',{},what(u.rights)),boxes={},apply=l=>{for(const k in boxes)boxes[k].checked=l.includes(k);say(text,what(l))};let last=Promise.resolve(),turn=0;
const save=()=>{const me=++turn,rights=Object.keys(boxes).filter(k=>boxes[k].checked);say(text,what(rights));
last=last.then(async()=>{try{const j=await api(url('users'),{name:u.name,rights});if(me==turn){u.rights=j.users.find(x=>x.name==u.name).rights;apply(u.rights);toast(`Rechte von ${u.name} gespeichert.`)}}catch{if(me==turn)apply(u.rights)}})};
const groups=RIGHTS.map(([title,l])=>h('fieldset',{},h('legend',{},title),l.map(([k,label,hint])=>{const c=check(label,{checked:u.rights.includes(k),onchange:()=>{const on=boxes[k].checked;for(const a in NEEDS){if(on&&a==k)boxes[NEEDS[a]].checked=true;if(!on&&NEEDS[a]==k)boxes[a].checked=false}save()}},[hint,extraHint(k,s,game)].filter(Boolean).map(tr).join(' '));boxes[k]=c.input;return c})));
return h('details',{class:'person',open:open.has(u.name),ontoggle:e=>e.target.open?open.add(u.name):open.delete(u.name)},h('summary',{},icon('next'),h('b',{},raw(u.name)),text),
h('div',{class:'presets actions'},h('span',{class:'muted'},'Schnellauswahl'),PRESETS.map(([t,l])=>h('button',{onclick:()=>{apply(l);save()}},t)),h('button',{class:'quiet danger',onclick:async()=>{if(await ask(`Zugriff von ${u.name} entfernen?`,`${u.name} sieht diesen Server danach nicht mehr.`,'Zugriff entfernen',true)){show(await api(url('users'),{name:u.name,remove:true}));toast(`Zugriff von ${u.name} entfernt.`)}}},'Zugriff entfernen')),h('div',{class:'rights'},groups))}
function show(j){people.replaceChildren(...j.users.map(person));if(!j.users.length)people.append(h('p',{class:'muted'},'Bisher haben nur Admins Zugriff.'));
const who=h('select',{'aria-label':'Benutzer'},j.available.map(n=>new Option(n)));
add.replaceChildren(j.available.length?form({class:'inline',style:'max-width:420px'},async()=>{const name=who.value;open.add(name);show(await api(url('users'),{name,rights:['start']}));toast(`${name} hinzugefügt.`)},who,h('button',{},'Benutzer hinzufügen')):h('p',{class:'muted'},j.users.length?'Alle Benutzer haben schon Zugriff. ':'Es gibt noch keine normalen Benutzer. ',h('a',{href:'#/benutzer'},'Benutzer anlegen')))}
api(url('users')).then(show);
return panel('Zugriff',h('p',{class:'lead'},'Lege fest, wer diesen Server sieht und was die Person hier darf. Admins dürfen immer alles.'),h('div',{class:'stack',style:'margin-top:16px'},people,add))}
