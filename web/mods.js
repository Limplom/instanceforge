// Karten für Mods und Modpacks, die Modpack-Suche und das Einlesen eigener Modpacks
import{tr}from'./i18n.js';
import{h,raw,say,api,short,field,form,filePick,upload,count,work}from'./ui.js';

function card(m,kind,label,run,loader){const ico=h('div',{class:'ico'},m.title[0]);
if(m.icon){const i=new Image();i.alt='';i.onload=()=>ico.replaceChildren(i);i.src=m.icon}
const b=h('button',{disabled:!!m.installed},m.installed?'Installiert':label);b.onclick=()=>run(m,b,t=>b.before(h('p',{class:'need'},t)));
return h('article',{class:'hit'},ico,h('div',{},h('a',{href:m.url||`https://modrinth.com/${kind}/${encodeURIComponent(m.slug)}`,target:'_blank',rel:'noopener',title:m.title},raw(m.title)),h('small',{},`von ${m.author}`),h('small',{},raw(tr(`${short(m.downloads)} Downloads`)+(loader?', '+m.loaders.join(', '):'')+(m.players?', '+tr('auch für Spieler gedacht'):'')+(kind=='mod'&&m.both?', '+tr('auch für alle Spieler nötig'):'')))),h('p',{title:m.desc},raw(m.desc)),m.blocked?h('p',{class:'need'},'Der Autor erlaubt den Download nur auf der CurseForge-Seite. Lade die ZIP dort herunter und hier hoch'):b)}

/// Trefferliste mit „Mehr anzeigen“. path endet so, dass &offset= angehängt werden kann.
export function results(o){const note=h('p',{class:'note muted',role:'status'}),hits=h('div',{class:'hits'}),more=h('button',{class:'more',hidden:true},'Mehr anzeigen');let run=0;
const add=l=>hits.append(...l.map(m=>card({...m,installed:o.has?.(m.id)},o.kind,o.label,o.pick,o.loader)));
async function load(path){const me=++run;say(note,'Lädt, das kann beim ersten Mal kurz dauern …');more.hidden=true;let j;
try{j=await api(path)}catch{if(me==run)say(note,'Die Suche hat nicht geklappt. Versuch es gleich noch einmal.');return}
if(me!=run)return;hits.replaceChildren();add(j.hits);say(note,j.hits.length||j.next?o.found(count(j.total)):'Nichts Passendes gefunden.');
const next=n=>{more.hidden=!n;more.onclick=()=>work(more,'Lädt …',async()=>{const k=await api(path+'&offset='+n);if(me!=run)return;add(k.hits);next(k.next)})};next(j.next)}
return{e:h('div',{},note,hits,more),load}}

/// Modpack-Suche bei Modrinth oder CurseForge. q ist das Suchfeld, filter hängt an der Adresse. Die Quelle bleibt bis zum Neuladen gewählt
const SOURCES={modrinth:'Modrinth',curseforge:'CurseForge'};let source='modrinth';
export function packSearch({q,pick,label,found,filter=''}){let timer,ready=false;const cf=()=>source=='curseforge';
const get=async(m,b)=>{if(!m.link)return pick(m);const own=await work(b,'Modpack wird geladen …',()=>api('/api/modpacks',{url:m.link}));if(b.isConnected)await pick(own)};
const r=results({kind:'modpack',label,pick:get,loader:true,found:n=>found?found(n):cf()?`${n} Modpacks auf CurseForge`:`${n} Modpacks auf Modrinth`});
const hint=h('p',{class:'note',hidden:true},'Für die Suche bei CurseForge brauchst du einen kostenlosen API-Schlüssel.',' ',h('a',{href:'#/einstellungen/curseforge'},'Schlüssel eintragen'));
const show=ok=>{hint.hidden=ok;r.e.hidden=!ok};
async function find(){if(cf()&&!ready){ready=(await api('/api/curseforge')).set;if(!cf())return;if(!ready)return show(false)}show(true);await r.load(`/api/modpacks?source=${source}${filter}&q=${encodeURIComponent(q.value)}`)}
const tabs=Object.entries(SOURCES).map(([k,t])=>h('button',{onclick:()=>{source=k;mark();find()}},t)),mark=()=>tabs.forEach((b,i)=>b.setAttribute('aria-pressed',Object.keys(SOURCES)[i]==source));mark();
q.oninput=()=>{clearTimeout(timer);timer=setTimeout(find,350)};
return{sources:h('div',{class:'sources',role:'group','aria-label':'Modpacks suchen bei'},tabs),e:h('div',{},hint,r.e),find}}

/// Eigenes Modpack als Datei oder Link; ruft pick mit dem geprüften Modpack auf
export function ownPack(pick){const box=h('div',{class:'stack'}),url=h('input',{type:'url',placeholder:'https://…',required:true}),msg=h('small',{role:'status'});
const send=async b=>{say(msg,'Modpack wird geladen, das kann etwas dauern …');box.inert=true;try{const m=await api('/api/modpacks',b);url.value='';await pick(m)}finally{msg.textContent='';box.inert=false}};
box.append(h('p',{class:'lead'},'Geht mit Modrinth (.mrpack), CurseForge (ZIP oder Link), fertigen Server-Packs (ZIP) und Exporten aus Prism Launcher oder MultiMC (ZIP).'),
h('div',{class:'actions'},filePick('Datei hochladen','.mrpack,.zip',f=>send(upload(f)))),
form({class:'inline wide'},()=>send({url:url.value}),Object.assign(url,{ariaLabel:tr('Link zum Modpack')}),h('button',{},'Link laden')),msg);return box}
