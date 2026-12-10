import { mount } from 'svelte';
import App from './App.svelte';
import './style.css';
const root = document.getElementById('app');
if (!root) throw new Error('Missing application root');
mount(App, { target: root });
