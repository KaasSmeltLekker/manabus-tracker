import { createApp } from "vue";
import { createPinia } from "pinia";
import "./theme";
import "./stores/shortcuts";
import App from "./App.vue";

createApp(App).use(createPinia()).mount("#app");
