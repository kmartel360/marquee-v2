<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue';
import { Pencil, Plus, Shield, Trash2 } from 'lucide-vue-next';
import ConfirmModal from '@/components/common/ConfirmModal.vue';
import ArchitecturalModal from '@/components/primitives/ArchitecturalModal.vue';
import PageTabs from '@/components/primitives/PageTabs.vue';
import {
  createRole,
  createUser,
  deleteRole,
  deleteUser,
  listRoles,
  listUsers,
  updateRole,
  updateUser,
  type RoleResponse,
  type UserResponse,
} from '@/api/iam';
import { ApiClientError } from '@/lib/api';

const ALL_PERMISSIONS = [
  'library.view',
  'library.manage',
  'library.delete',
  'calendar.view',
  'queue.view',
  'queue.manage',
  'system.settings',
  'system.users',
  'system.audit',
];

const activeTab = ref<'users' | 'roles'>('users');
const loading = ref(true);
const error = ref('');
const users = ref<UserResponse[]>([]);
const roles = ref<RoleResponse[]>([]);

// User modal
const userModalOpen = ref(false);
const userEditId = ref<string | null>(null);
const savingUser = ref(false);
const userForm = reactive({
  username: '',
  email: '',
  password: '',
  disabled: false,
  role_ids: [] as string[],
});

// Role modal
const roleModalOpen = ref(false);
const roleEditId = ref<string | null>(null);
const savingRole = ref(false);
const roleForm = reactive({
  name: '',
  description: '',
  permissions: [] as string[],
});

const deleteTarget = ref<{ kind: 'user' | 'role'; id: string; label: string } | null>(null);
const deleting = ref(false);

const tabs = computed(() => [
  { id: 'users', label: 'Users', count: users.value.length },
  { id: 'roles', label: 'Roles & Permissions', count: roles.value.length },
]);

async function loadAll(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    const [u, r] = await Promise.all([listUsers(), listRoles()]);
    users.value = u;
    roles.value = r;
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to load users and roles.';
  } finally {
    loading.value = false;
  }
}

function openCreateUser(): void {
  userEditId.value = null;
  userForm.username = '';
  userForm.email = '';
  userForm.password = '';
  userForm.disabled = false;
  userForm.role_ids = roles.value[0] ? [String(roles.value[0].id)] : [];
  userModalOpen.value = true;
}

function openEditUser(u: UserResponse): void {
  userEditId.value = String(u.id);
  userForm.username = u.username;
  userForm.email = u.email ?? '';
  userForm.password = '';
  userForm.disabled = u.disabled;
  userForm.role_ids = roles.value
    .filter((r) => u.roles.includes(r.name))
    .map((r) => String(r.id));
  userModalOpen.value = true;
}

function toggleRoleId(id: string): void {
  const idx = userForm.role_ids.indexOf(id);
  if (idx >= 0) userForm.role_ids.splice(idx, 1);
  else userForm.role_ids.push(id);
}

async function saveUser(): Promise<void> {
  if (!userForm.username.trim()) return;
  savingUser.value = true;
  error.value = '';
  try {
    if (userEditId.value) {
      await updateUser(userEditId.value, {
        username: userForm.username.trim(),
        email: userForm.email.trim() || null,
        password: userForm.password.trim() || undefined,
        disabled: userForm.disabled,
        role_ids: userForm.role_ids,
      });
    } else {
      await createUser({
        username: userForm.username.trim(),
        email: userForm.email.trim() || null,
        password: userForm.password.trim() || null,
        disabled: userForm.disabled,
        role_ids: userForm.role_ids,
      });
    }
    userModalOpen.value = false;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save user.';
  } finally {
    savingUser.value = false;
  }
}

function openCreateRole(): void {
  roleEditId.value = null;
  roleForm.name = '';
  roleForm.description = '';
  roleForm.permissions = ['library.view'];
  roleModalOpen.value = true;
}

function openEditRole(r: RoleResponse): void {
  roleEditId.value = String(r.id);
  roleForm.name = r.name;
  roleForm.description = r.description ?? '';
  roleForm.permissions = [...r.permissions];
  roleModalOpen.value = true;
}

function togglePerm(p: string): void {
  const idx = roleForm.permissions.indexOf(p);
  if (idx >= 0) roleForm.permissions.splice(idx, 1);
  else roleForm.permissions.push(p);
}

async function saveRole(): Promise<void> {
  if (!roleForm.name.trim()) return;
  savingRole.value = true;
  error.value = '';
  const body = {
    name: roleForm.name.trim(),
    description: roleForm.description.trim() || null,
    permissions: roleForm.permissions,
  };
  try {
    if (roleEditId.value) await updateRole(roleEditId.value, body);
    else await createRole(body);
    roleModalOpen.value = false;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Failed to save role.';
  } finally {
    savingRole.value = false;
  }
}

async function confirmDelete(): Promise<void> {
  if (!deleteTarget.value) return;
  deleting.value = true;
  error.value = '';
  try {
    if (deleteTarget.value.kind === 'user') await deleteUser(deleteTarget.value.id);
    else await deleteRole(deleteTarget.value.id);
    deleteTarget.value = null;
    await loadAll();
  } catch (err) {
    error.value = err instanceof ApiClientError ? err.message : 'Delete failed.';
  } finally {
    deleting.value = false;
  }
}

onMounted(() => void loadAll());
</script>

<template>
  <div class="space-y-4 max-w-5xl min-w-0">
    <p class="text-sm text-muted">
      Manage user accounts, role assignments, and granular RBAC permissions. Last-Admin lockout protection is enforced server-side.
    </p>

    <PageTabs v-model="activeTab" :tabs="tabs" aria-label="IAM sections" />

    <p v-if="error" class="alert alert-err" role="alert">{{ error }}</p>
    <div v-if="loading" class="py-12 text-center text-xs font-mono text-muted">Loading IAM…</div>

    <!-- Users -->
    <section v-else-if="activeTab === 'users'" class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateUser">
          <Plus class="h-3.5 w-3.5" />
          <span>Add User</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="u in users"
          :key="u.id"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
        >
          <div class="min-w-0 space-y-0.5">
            <div class="flex flex-wrap items-center gap-2">
              <span class="text-sm font-semibold text-fg">{{ u.username }}</span>
              <span
                v-for="role in u.roles"
                :key="role"
                class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-obi text-fg rounded-chip"
              >
                {{ role }}
              </span>
              <span v-if="u.disabled" class="px-1.5 py-0.5 font-mono text-[10px] bg-err-soft text-err rounded-chip">
                Disabled
              </span>
            </div>
            <div v-if="u.email" class="font-mono text-xs text-muted">{{ u.email }}</div>
          </div>
          <div class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditUser(u)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'user', id: u.id, label: u.username }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- Roles -->
    <section v-else class="space-y-3">
      <div class="flex justify-end">
        <button type="button" class="btn btn-primary" @click="openCreateRole">
          <Plus class="h-3.5 w-3.5" />
          <span>Add Role</span>
        </button>
      </div>
      <div class="divide-y divide-border border border-border rounded-ui bg-card">
        <div
          v-for="r in roles"
          :key="String(r.id)"
          class="p-3.5 flex flex-col sm:flex-row sm:items-center justify-between gap-2 min-w-0"
        >
          <div class="min-w-0 space-y-1">
            <div class="flex items-center gap-2">
              <Shield class="h-3.5 w-3.5 text-accent" />
              <span class="text-sm font-semibold text-fg">{{ r.name }}</span>
              <span v-if="r.is_system" class="px-1.5 py-0.5 font-mono text-[10px] uppercase bg-obi border border-border text-muted rounded-chip">
                System
              </span>
            </div>
            <div class="flex flex-wrap gap-1">
              <span
                v-for="perm in r.permissions"
                :key="perm"
                class="px-1.5 py-0.5 font-mono text-[10px] border border-border bg-bg text-muted rounded-chip"
              >
                {{ perm }}
              </span>
            </div>
          </div>
          <div v-if="!r.is_system" class="flex items-center gap-1.5 shrink-0">
            <button type="button" class="btn btn-sm" @click="openEditRole(r)">
              <Pencil class="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              class="btn btn-sm text-err"
              @click="deleteTarget = { kind: 'role', id: String(r.id), label: r.name }"
            >
              <Trash2 class="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- User Modal -->
    <ArchitecturalModal
      :open="userModalOpen"
      :title="userEditId ? 'Edit User' : 'Add User'"
      size="md"
      :busy="savingUser"
      @close="userModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveUser">
        <label class="block space-y-1">
          <span class="micro-label">Username</span>
          <input v-model="userForm.username" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Email</span>
          <input v-model="userForm.email" type="email" class="field text-base sm:text-sm" />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Password {{ userEditId ? '(leave blank to keep)' : '' }}</span>
          <input v-model="userForm.password" type="password" class="field text-base sm:text-sm" autocomplete="new-password" />
        </label>
        <div class="space-y-1.5">
          <span class="micro-label">Roles</span>
          <div class="flex flex-wrap gap-1.5">
            <button
              v-for="r in roles"
              :key="String(r.id)"
              type="button"
              class="px-2.5 py-1 text-xs font-mono border rounded-chip cursor-pointer"
              :class="userForm.role_ids.includes(String(r.id)) ? 'border-accent bg-accent text-accent-fg' : 'border-border bg-bg text-muted'"
              @click="toggleRoleId(String(r.id))"
            >
              {{ r.name }}
            </button>
          </div>
        </div>
        <label class="inline-flex items-center gap-2 text-xs text-fg cursor-pointer">
          <input v-model="userForm.disabled" type="checkbox" class="accent-[var(--accent)]" />
          <span>Disable account</span>
        </label>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="userModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingUser" @click="saveUser">Save</button>
      </template>
    </ArchitecturalModal>

    <!-- Role Modal -->
    <ArchitecturalModal
      :open="roleModalOpen"
      :title="roleEditId ? 'Edit Role' : 'Add Role'"
      size="md"
      :busy="savingRole"
      @close="roleModalOpen = false"
    >
      <form class="space-y-3" @submit.prevent="saveRole">
        <label class="block space-y-1">
          <span class="micro-label">Role Name</span>
          <input v-model="roleForm.name" type="text" class="field text-base sm:text-sm" required />
        </label>
        <label class="block space-y-1">
          <span class="micro-label">Description</span>
          <input v-model="roleForm.description" type="text" class="field text-base sm:text-sm" />
        </label>
        <div class="space-y-1.5">
          <span class="micro-label">Permissions</span>
          <div class="grid grid-cols-2 gap-2">
            <label
              v-for="p in ALL_PERMISSIONS"
              :key="p"
              class="inline-flex items-center gap-2 text-xs font-mono text-fg cursor-pointer"
            >
              <input
                type="checkbox"
                class="accent-[var(--accent)]"
                :checked="roleForm.permissions.includes(p)"
                @change="togglePerm(p)"
              />
              <span>{{ p }}</span>
            </label>
          </div>
        </div>
      </form>
      <template #footer>
        <button type="button" class="btn" @click="roleModalOpen = false">Cancel</button>
        <button type="button" class="btn btn-primary" :disabled="savingRole" @click="saveRole">Save</button>
      </template>
    </ArchitecturalModal>

    <ConfirmModal
      :open="Boolean(deleteTarget)"
      title="Confirm Deletion"
      :message="deleteTarget ? `Delete '${deleteTarget.label}'?` : null"
      confirm-label="Delete"
      danger
      :busy="deleting"
      @close="deleteTarget = null"
      @confirm="confirmDelete"
    />
  </div>
</template>
