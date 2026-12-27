import React from 'react';
import ReactDOM from 'react-dom/client';
import '@/styles/tokens.css';
import '@/styles/glass.css';
import { BlackHoleApp } from './BlackHoleApp';

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <BlackHoleApp />
  </React.StrictMode>,
);
