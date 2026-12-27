// Mods für Steam-Spiele: aus dem Workshop (über Links), von Thunderstore oder uMod (beide mit Suche)
import{tr}from'./i18n.js';
import{h,raw,say,api,ask,toast,work,form,panel,check,filePick}from'./ui.js';
import{results}from'./mods.js';

const HELP={
gmod:'Spieler laden die Addons beim Beitreten automatisch aus dem Workshop.',
dayz:'Spieler brauchen dieselben Mods. Der DayZ-Launcher lädt sie beim Beitreten aus dem Workshop.',
pz:'Spieler laden die Mods beim Beitreten automatisch aus dem Workshop.',
ark:'Spieler laden die Mods beim Beitreten automatisch aus dem Workshop.',
arma3:'Auch die Spieler brauchen diese Mods. Setzt eine Mod andere voraus, füg die ebenfalls hinzu: Steam zeigt sie auf ihrer Seite unter „Benötigte Inhalte“. Szenarien stellst du danach im Reiter „Config“ als Mission ein, den Namen dafür zeigt die Liste.',
valheim:'Viele Mods müssen auch die Spieler installiert haben, am besten mit demselben Mod-Manager und denselben Versionen.',
rust:'Plugins laufen nur auf dem Server, Spieler brauchen nichts zu installieren. Oxide, das sie lädt, richtet das Panel selbst ein. Mit Oxide steht der Server in der Serverliste unter „Modded“. Nimm deshalb „vanilla“ aus den Merkmalen in der Config, falls es dort steht.'};
// Texte zu den Quellen mit Suche
const SHOPS={
thunderstore:{find:'Mod auf Thunderstore suchen',found:n=>`${n} Mods für diesen Server`,gone:l=>`Braucht zusätzlich ${l}. Das gibt es auf Thunderstore nicht mehr.`},
umod:{find:'Plugin auf uMod suchen',found:n=>`${n} Plugins für Rust`,gone:l=>`Braucht zusätzlich ${l}. Das gibt es auf uMod nicht, du musst es selbst nach oxide/plugins hochladen.`,
none:'Noch keine Plugins installiert.',ask:'Das Plugin wird gelöscht. Seine Einstellungen und Daten bleiben im Ordner oxide.',yes:'Plugin entfernen'}};

export function addons({s,url,body,game}){const shop=game.mods=='workshop',store=SHOPS[game.mods]||{},list=h('div',{class:'wide'}),head=h('p',{class:'note muted',role:'status'}),update=h('button',{},'Alle aktualisieren');
let state=s.state,last='',ids=new Set();
const locked=()=>shop&&state!='stopped';
const send=async b=>{const j=await api(url('addons'),b);if(j.loading)state='installing';await load();
// Oxide lädt gleich darauf nach, erst dann steht fest, ob das Plugin läuft
if(game.mods=='umod')setTimeout(()=>list.isConnected&&load(),8000);if(j.restart)toast('Gespeichert. Gilt ab dem nächsten Neustart.');return j};
const absent=j=>j.missing?.length&&toast(`Nicht gefunden: ${j.missing.join(', ')}`,true);

function item(m){const ico=h('div',{class:'ico'},(m.title||'?')[0]);if(m.icon){const i=new Image();i.alt='';i.onload=()=>ico.replaceChildren(i);i.src=m.icon}
const loading=m.missing&&state=='installing',info=[m.author&&tr(`von ${m.author}`),m.version,loading?'Lädt …':m.missing?'Nicht geladen':m.update&&'Neue Version verfügbar'].filter(Boolean).map(tr).join(', ');
const on=()=>[...parts.querySelectorAll('input')].filter(i=>i.checked).map(i=>i.value);
const parts=h('div',{class:'parts'},(m.parts||[]).map(p=>{const c=check(s.game=='pz'?raw(p.name):p.name,{checked:p.on,value:p.id,onchange:async()=>{try{await send({do:'parts',id:m.id,title:m.title,on:on()})}catch{last='';await load()}}});return c}));
return h('article',{class:'addon'},ico,h('div',{},h('a',{href:m.url,target:'_blank',rel:'noopener'},raw(m.title||m.id)),info&&h('small',{},raw(info)),
m.needs?.length>0&&h('p',{class:'need'},`Braucht zusätzlich: ${m.needs.join(', ')}`),
m.note&&h('p',{class:'need'},m.note),
m.parts?.length>1&&!m.parts.some(p=>p.on)&&h('p',{class:'need'},'Enthält mehrere Mods. Wähle aus, welche der Server laden soll.'),
m.parts?.length>0&&parts),
// Oxide geht mit dem letzten Plugin von selbst
!/^Oxide\.Rust$/.test(m.id)&&h('button',{class:'quiet',disabled:locked(),onclick:async e=>{if(await ask(`„${m.title||m.id}“ entfernen?`,store.ask||'Die Dateien der Mod werden gelöscht. Welten, die sie benutzen, können danach Teile verlieren. Mach am besten vorher ein Backup.',store.yes||'Mod entfernen',true))await work(e.target,'',()=>send({do:'remove',id:m.id,title:m.title})).then(absent)}},'Entfernen'))}

async function load(){const j=await api(url('addons')),now=JSON.stringify([j,state]);if(now==last)return;last=now;ids=new Set(j.items.map(i=>i.id));
update.hidden=!j.items.length;update.disabled=locked();
say(head,state=='installing'?'Mods werden geladen, den Fortschritt zeigt die Konsole.':locked()?'Zum Hinzufügen oder Entfernen muss der Server gestoppt sein.':'');head.hidden=!head.textContent;
if(add)for(const e of add.elements)e.disabled=locked();
if(preset){preset.classList.toggle('busy',locked());preset.querySelector('input').disabled=locked()}
list.replaceChildren(...(j.items.length?j.items.map(item):[h('p',{class:'muted'},store.none||'Noch keine Mods installiert.')]))}
update.onclick=()=>work(update,'Sucht …',()=>send({do:'update'}).then(absent));

let add,preset,find=()=>{};const parts=[head,panel(h('span',{},'Installiert'),h('div',{class:'stack'},update,list))];
if(shop){const link=h('input',{placeholder:'https://steamcommunity.com/sharedfiles/filedetails/?id=…',required:true,'aria-label':'Link aus dem Steam-Workshop'});
add=form({class:'inline wide'},async()=>{absent(await send({do:'add',id:link.value}));link.value=''},link,h('button',{class:'primary'},'Hinzufügen'));
parts.splice(1,0,panel('Aus dem Steam-Workshop',h('div',{class:'stack'},h('p',{class:'lead'},tr('Link zu einer Mod oder einer ganzen Sammlung einfügen.')+' '+tr(HELP[s.game]||'')),add,
// Der Launcher speichert eine Vorlage als HTML-Datei mit den Links aller Mods
s.game=='arma3'&&h('div',{},preset=filePick('Vorlage aus dem Arma-3-Launcher','.html',async f=>{try{const links=[...(await f.text()).matchAll(/filedetails\/\?id=(\d+)/g)].map(m=>m[1]);if(!links.length)return toast('In dieser Datei stehen keine Mods aus dem Workshop.',true);absent(await send({do:'add',id:links.join(' '),title:f.name}))}catch{}})))))}
else{const q=h('input',{type:'search',placeholder:store.find,'aria-label':store.find});let timer;
const r=results({label:'Installieren',has:id=>ids.has(id),found:store.found,pick:async(m,b,note)=>{const j=await work(b,'Installiert …',()=>send({do:'add',id:m.id,title:m.title}));b.disabled=true;say(b,'Installiert');if(j.missing.length)note(store.gone(j.missing.join(', ')))}});
find=()=>r.load(url('addons/search?q='+encodeURIComponent(q.value)));q.oninput=()=>{clearTimeout(timer);timer=setTimeout(find,350)};
parts.push(h('div',{class:'finder',style:'margin-top:24px'},q),h('p',{class:'lead'},HELP[s.game]||''),r.e)}
body.append(...parts);load().then(find);
return{tick(j){if(j.state!=state){state=j.state;load()}}}}
