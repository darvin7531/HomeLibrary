<script lang="ts">
 import {onDestroy} from 'svelte';
 import {client,type UserCollection,type CollectionMember} from './client';
 let {busy,member,refresh,onChange,onBrowse}:{
  busy:boolean;member?:CollectionMember;refresh:number;onChange:()=>void;
  onBrowse?:(id:string,name:string)=>void;
 }=$props();
 let items=$state<UserCollection[]>([]);
 let name=$state('');
 let selected=$state('');
 let rename=$state('');
 let deleting=$state(false);
 let pending=$state(false);
 let error=$state('');
 let generation=0;
 onDestroy(()=>{generation++;});
 async function reload(){
  const token=++generation;pending=true;error='';
  try{
   const next=await client.collections();
   if(token!==generation)return;
   items=next;
   if(!items.some(c=>c.id===selected)){selected='';rename='';deleting=false;}
  }catch(e){if(token===generation)error=String(e);}
  finally{if(token===generation)pending=false;}
 }
 $effect(()=>{refresh;void reload();});
 async function change(work:()=>Promise<unknown>){
  const token=++generation;pending=true;error='';
  try{await work();if(token===generation){onChange();await reload();}}
  catch(e){if(token===generation)error=String(e);}
  finally{if(token===generation)pending=false;}
 }
 function create(){void change(async()=>{await client.createCollection(name);name='';});}
 function choose(id:string){selected=id;rename=items.find(c=>c.id===id)?.name??'';deleting=false;}
 function saveName(c:UserCollection){void change(()=>client.renameCollection(c.id,rename,c.revision));}
 function remove(c:UserCollection){void change(async()=>{await client.deleteCollection(c.id,c.revision);selected='';deleting=false;});}
 function has(c:UserCollection){return member!==undefined&&c.members.some(m=>m.kind===member?.kind&&m.id===member?.id);}
 function toggle(c:UserCollection,present:boolean){if(member)void change(()=>client.setCollectionMember(c.id,member!,present,c.revision));}
</script>
<section class="details-panel" aria-label="Коллекции">
 <div class="section-title"><h2>{member?'Добавить в коллекции':'Мои коллекции'}</h2><button class="secondary" disabled={busy||pending} onclick={()=>void reload()}>Обновить</button></div>
 {#if error}<p role="alert">{error}</p>{/if}
 {#if pending}<p role="status">Загрузка коллекций…</p>{/if}
 {#if member}
  {#each items as c (c.id)}
   <label><input type="checkbox" checked={has(c)} disabled={busy||pending} onchange={e=>{const desired=e.currentTarget.checked;e.currentTarget.checked=has(c);toggle(c,desired);}}/> {c.name} ({c.members.length})</label>
  {:else}<p>Сначала создайте коллекцию.</p>{/each}
 {:else}
  <form class="import-actions" onsubmit={e=>{e.preventDefault();create();}}>
   <label>Новая коллекция <input bind:value={name} maxlength="256" disabled={busy||pending} required/></label>
   <button class="primary" type="submit" disabled={busy||pending||!name.trim()}>Создать</button>
  </form>
  {#each items as c (c.id)}
   <div class="audiobook-entry"><strong>{c.name} · {c.members.length} изданий</strong><div><button class="secondary" disabled={busy||pending} onclick={()=>onBrowse?.(c.id,c.name)}>Открыть</button><button class="secondary" disabled={busy||pending} onclick={()=>choose(c.id)}>Управление</button></div></div>
   {#if selected===c.id}
    <form onsubmit={e=>{e.preventDefault();saveName(c);}}>
     <label>Название <input bind:value={rename} maxlength="256" required disabled={busy||pending}/></label>
     <button class="primary" type="submit" disabled={busy||pending||!rename.trim()}>Переименовать</button>
     <button class="secondary" type="button" disabled={busy||pending} onclick={()=>deleting=true}>Удалить</button>
     {#if deleting}<p>Удалить только подборку «{c.name}»? Книги, файлы и прогресс останутся.</p><button class="secondary" type="button" disabled={busy||pending} onclick={()=>remove(c)}>Подтвердить удаление</button><button class="secondary" type="button" onclick={()=>deleting=false}>Отмена</button>{/if}
    </form>
   {/if}
  {:else}<p>Создайте подборку и добавьте книги через «Сведения».</p>{/each}
 {/if}
 <p>Коллекции локальные; до 128 подборок, до 512 изданий в каждой.</p>
</section>
