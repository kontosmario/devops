# React — Guía

## 1. Hooks fundamentales

**Palabras clave**: `snapshot`, `batching`, `event handler`

### Básico

**1. ¿Cuál es la diferencia entre `useState` y `useReducer`?**

`useState` es para estado simple. `useReducer` es para estado complejo.

```tsx
const [count, setCount] = useState(0);
```

---

**2. ¿Qué pasa si llamás un Hook dentro de un `if`?**

Rompe las Rules of Hooks.

---

### Senior

**14. ¿Cuándo usarías `useReducer` sobre `useState` en un form complejo?**

Cuando los campos tienen interdependencias.

---

## 7. Async / Data fetching

### Senior

**84. ¿Cómo implementás optimistic updates con React Query?**

Ver respuesta #53.
